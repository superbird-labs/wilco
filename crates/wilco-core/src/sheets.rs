//! Sheets: every finished answer, picture, recording's words and spoken words
//! is kept as a folder under the app's data folder, with `sheet.json` and the
//! files it made. Sheets are never sent anywhere; delete is real deletion.
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ask,
    Draw,
    Listen,
    Speak,
    Workshop,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Sheet {
    /// The folder's name; set when the sheet is saved or listed.
    #[serde(default)]
    pub id: String,
    pub kind: Kind,
    pub title: String,
    /// Seconds since 1970.
    pub created: u64,
    /// What was asked, described, listened to or said.
    pub prompt: String,
    /// Ask: the whole conversation, as (role, text).
    #[serde(default)]
    pub turns: Vec<(String, String)>,
    /// Listen: the words written down.
    #[serde(default)]
    pub text: String,
    /// Files in the sheet's folder: Draw's picture.
    #[serde(default)]
    pub files: Vec<String>,
    /// Seeds the sheet's pen trace.
    pub seed: u64,
    #[serde(default)]
    pub model: Option<String>,
    /// How long it took, in milliseconds.
    #[serde(default)]
    pub took_ms: u64,
    /// A job's steps, so a reopened session shows its trail.
    #[serde(default)]
    pub steps: Vec<StepRecord>,
    /// Documents and pages the conversation holds, as the text Wilco read.
    #[serde(default)]
    pub attached: Vec<Attached>,
    /// Ask: the voice calls held in this conversation, oldest first.
    #[serde(default)]
    pub calls: Vec<Call>,
    /// Ask: when each question was asked (seconds since 1970), for the newest
    /// questions of `turns`; older ones in a sheet from before have none.
    #[serde(default)]
    pub asked_at: Vec<u64>,
    /// Listen: the recording's length, size, sound and where each part starts.
    #[serde(default)]
    pub recording: Option<Recording>,
    /// Draw: what the drawing engine was given and where the picture was saved.
    #[serde(default)]
    pub drawn: Option<Drawn>,
    /// Workshop: the job, its project and how it ended.
    #[serde(default)]
    pub workshop: Option<ShopRecord>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ShopRecord {
    pub project: String,
    pub name: String,
    pub mode: crate::workshop::paths::Mode,
    pub job: String,
    pub ended: Option<crate::workshop::ledger::End>,
    pub files: Vec<crate::workshop::event::Changed>,
    pub commands: u32,
    pub tests: Option<String>,
    pub asked: u32,
    /// What an Undo did not put back, as lines to show.
    pub left_out: Vec<String>,
    /// Changed files past the end of `files`.
    #[serde(default)]
    pub more_files: u32,
    /// The project's id, for the workshop's address.
    #[serde(default)]
    pub project_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StepRecord {
    pub tool: String,
    pub text: String,
    pub ms: u64,
    pub failed: bool,
    /// An approval's answer.
    #[serde(default)]
    pub note: Option<String>,
    /// A file of the sheet with this step's diff or output.
    #[serde(default)]
    pub file: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Attached {
    pub name: String,
    /// "document" or "page".
    pub kind: String,
    /// The path or address it came from.
    pub from: String,
    pub pages: u32,
    /// Cited by page (a PDF) rather than by part.
    #[serde(default)]
    pub paged: bool,
    /// Words read: kept by older versions for the web pages they read.
    #[serde(default)]
    pub words: u32,
    /// The text Wilco read, a file in the sheet's folder (written with [`add_file`]).
    pub text_file: String,
}

/// A voice call: who was on the line, when, and each turn with its time.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Call {
    /// The model that answered.
    pub model: String,
    /// When it started, in seconds since 1970, and how long it lasted, in milliseconds.
    pub started: u64,
    pub ms: u64,
    pub turns: Vec<CallTurn>,
}

/// One turn of a call. `at` and `ms`: when it started from the call's start, and how long
/// it lasted, in milliseconds.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CallTurn {
    /// "you" for the person, "them" for the model.
    pub who: String,
    /// What was said, or for an answer what was written.
    pub text: String,
    /// An answer cut into: only the part said out loud before the person cut in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    pub at: u64,
    pub ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Recording {
    pub length_ms: u64,
    /// The file's size; the file itself is never kept.
    pub bytes: u64,
    pub parts: Vec<Part>,
    /// How loud, 0 to 100, each half second.
    pub peaks: Vec<u8>,
}

/// A part of a recording's words and where it starts.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Part {
    pub at_ms: u64,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Drawn {
    pub prompt: String,
    pub path: String,
    pub steps: u32,
}

const RECORD: &str = "sheet.json";

/// `~/.local/share/wilco/sheets`.
pub fn root() -> PathBuf {
    crate::engines::data_root().join("sheets")
}

impl Sheet {
    /// A new sheet made now, titled by the first line of `prompt`.
    pub fn new(kind: Kind, prompt: &str) -> Sheet {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let first = prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        let mut title: String = first.trim().chars().take(80).collect();
        if title.len() < first.trim().len() {
            title.push('…');
        }
        Sheet {
            id: String::new(),
            kind,
            title,
            created: now.as_secs(),
            prompt: prompt.to_string(),
            turns: vec![],
            text: String::new(),
            files: vec![],
            seed: (now.as_nanos() % 100_000) as u64,
            model: None,
            took_ms: 0,
            steps: vec![],
            attached: vec![],
            calls: vec![],
            asked_at: vec![],
            recording: None,
            drawn: None,
            workshop: None,
        }
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what.to_string())
}

/// A plain name inside one folder: no separators, no `..`, nothing hidden.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The folder of sheet `id`, only if it is one of ours.
pub fn folder(root: &Path, id: &str) -> io::Result<PathBuf> {
    if !plain(id) {
        return Err(invalid("That is not a sheet."));
    }
    let p = root.join(id);
    if !p.join(RECORD).is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "That sheet is gone.",
        ));
    }
    Ok(p)
}

/// Saves a new sheet with its files into a folder of its own, never into one
/// that exists. Returns its id. A Listen sheet keeps only words: the
/// recording, from a file or the microphone, is never stored.
pub fn save(root: &Path, sheet: &Sheet, files: &[(&str, &[u8])]) -> io::Result<String> {
    if sheet.kind == Kind::Listen && !files.is_empty() {
        return Err(invalid("A recording is never kept, only its words."));
    }
    if !files.iter().all(|(n, _)| plain(n) && *n != RECORD) {
        return Err(invalid("A sheet's file needs a plain name."));
    }
    std::fs::create_dir_all(root)?;
    let stamp = crate::draw::now_stamp().replace(' ', "-");
    let (id, dir) = (1..1000)
        .map(|n| match n {
            1 => stamp.clone(),
            n => format!("{stamp}-{n}"),
        })
        .find_map(|id| {
            let dir = root.join(&id);
            match std::fs::create_dir(&dir) {
                Ok(()) => Some(Ok((id, dir))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(e)),
            }
        })
        .unwrap_or(Err(io::Error::other("too many sheets this second")))?;
    let mut sheet = sheet.clone();
    sheet.id = id.clone();
    sheet.files = files.iter().map(|(n, _)| n.to_string()).collect();
    let written = files
        .iter()
        .try_for_each(|(n, bytes)| create_new(&dir.join(n), bytes))
        .and_then(|_| create_new(&dir.join(RECORD), &json(&sheet)?));
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&dir); // no half sheet left behind
        return Err(e);
    }
    Ok(id)
}

fn create_new(p: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(p)?
        .write_all(bytes)
}

fn json(sheet: &Sheet) -> io::Result<Vec<u8>> {
    serde_json::to_vec_pretty(sheet).map_err(io::Error::other)
}

/// Rewrites sheet `id`'s record (a conversation that went on); its files stay.
pub fn update(root: &Path, id: &str, sheet: &Sheet) -> io::Result<()> {
    let dir = folder(root, id)?;
    let mut sheet = sheet.clone();
    sheet.id = id.to_string();
    let tmp = dir.join(".sheet.json.new");
    std::fs::write(&tmp, json(&sheet)?)?;
    std::fs::rename(tmp, dir.join(RECORD))
}

/// Adds a new file to sheet `id` (a picture drawn later in its conversation); never over one there.
pub fn add_file(root: &Path, id: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
    if !plain(name) || name == RECORD {
        return Err(invalid("A sheet's file needs a plain name."));
    }
    create_new(&folder(root, id)?.join(name), bytes)
}

/// Adds a copy of the file at `from` to sheet `id`, read in pieces; never over one there.
pub fn add_file_from(root: &Path, id: &str, name: &str, from: &Path) -> io::Result<()> {
    if !plain(name) || name == RECORD {
        return Err(invalid("A sheet's file needs a plain name."));
    }
    let mut src = std::fs::File::open(from)?;
    let at = folder(root, id)?.join(name);
    let mut dst = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&at)?;
    if let Err(e) = io::copy(&mut src, &mut dst) {
        let _ = std::fs::remove_file(&at); // no half file left behind
        return Err(e);
    }
    Ok(())
}

/// Deletes a file of sheet `id` (a document taken out of its conversation).
pub fn remove_file(root: &Path, id: &str, name: &str) -> io::Result<()> {
    if !plain(name) || name == RECORD {
        return Err(invalid("That is not a file of this sheet."));
    }
    std::fs::remove_file(folder(root, id)?.join(name))
}

/// Every sheet, newest first.
/// shortcut: a directory scan each time, move to an index if listing gets slow past thousands of sheets.
/// Sheet `id` alone, read from its own folder.
pub fn read(root: &Path, id: &str) -> io::Result<Sheet> {
    let bytes = std::fs::read(folder(root, id)?.join(RECORD))?;
    let mut s: Sheet = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    s.id = id.to_string();
    Ok(s)
}

pub fn list(root: &Path) -> Vec<Sheet> {
    let mut all: Vec<Sheet> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_str()?.to_string();
            let bytes = std::fs::read(e.path().join(RECORD)).ok()?;
            let mut s: Sheet = serde_json::from_slice(&bytes).ok()?;
            s.id = id;
            Some(s)
        })
        .collect();
    all.sort_by(|a, b| (b.created, &b.id).cmp(&(a.created, &a.id)));
    all
}

/// A file the sheet made, by its name in the sheet.
pub fn file(root: &Path, id: &str, name: &str) -> io::Result<Vec<u8>> {
    if !plain(name) || name == RECORD {
        return Err(invalid("That is not a file of this sheet."));
    }
    std::fs::read(folder(root, id)?.join(name))
}

/// Deletes sheet `id` and everything in it, for real.
pub fn delete(root: &Path, id: &str) -> io::Result<()> {
    std::fs::remove_dir_all(folder(root, id)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(kind: Kind, prompt: &str, created: u64) -> Sheet {
        Sheet {
            created,
            ..Sheet::new(kind, prompt)
        }
    }

    #[test]
    fn remove_file_takes_only_a_plain_file_of_the_sheet() {
        let t = tempfile::tempdir().unwrap();
        let id = save(t.path(), &sheet(Kind::Ask, "q", 1), &[("a.txt", b"x")]).unwrap();
        std::fs::write(t.path().join("outside.txt"), b"keep").unwrap();
        for bad in ["../outside.txt", RECORD, ".hidden", ""] {
            assert!(remove_file(t.path(), &id, bad).is_err(), "{bad}");
        }
        assert!(t.path().join("outside.txt").exists());
        remove_file(t.path(), &id, "a.txt").unwrap();
        assert!(file(t.path(), &id, "a.txt").is_err());
        assert!(list(t.path())[0].id == id, "the sheet stays");
    }

    #[test]
    fn a_call_is_kept_turn_by_turn_and_old_sheets_have_none() {
        let t = tempfile::tempdir().unwrap();
        let mut s = sheet(Kind::Ask, "barn", 100);
        s.calls.push(Call {
            model: "qwen3.6-27b".into(),
            started: 100,
            ms: 9000,
            turns: vec![
                CallTurn {
                    who: "you".into(),
                    text: "Wire the barn?".into(),
                    said: None,
                    at: 400,
                    ms: 1800,
                },
                CallTurn {
                    who: "them".into(),
                    text: "Yes. Run a second line.".into(),
                    said: Some("Yes. Run a…".into()),
                    at: 3100,
                    ms: 2200,
                },
            ],
        });
        let id = save(t.path(), &s, &[]).unwrap();
        let back = list(t.path()).remove(0);
        assert_eq!(back.calls, s.calls);
        // as stored: plain names, and no `said` where the answer was said whole
        let raw = std::fs::read_to_string(t.path().join(&id).join(RECORD)).unwrap();
        let raw: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            raw["calls"][0]["turns"][0],
            serde_json::json!({"who": "you", "text": "Wire the barn?", "at": 400, "ms": 1800})
        );
        // a sheet from before calls were kept reads as having none
        let old = r#"{"kind":"ask","title":"t","created":1,"prompt":"p","seed":1}"#;
        let old: Sheet = serde_json::from_str(old).unwrap();
        assert!(old.calls.is_empty());
    }

    #[test]
    fn one_sheet_is_read_from_its_own_folder_only() {
        let t = tempfile::tempdir().unwrap();
        let id = save(t.path(), &sheet(Kind::Ask, "mine", 1), &[]).unwrap();
        assert_eq!(read(t.path(), &id).unwrap().title, "mine");
        assert_eq!(read(t.path(), &id).unwrap().id, id);
        assert!(read(t.path(), "../etc").is_err());
        assert!(read(t.path(), "nope").is_err());
    }

    #[test]
    fn old_sheets_open_without_the_new_fields() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("old");
        std::fs::create_dir_all(&dir).unwrap();
        let old = r#"{"kind":"listen","title":"a.mp3","created":1,"prompt":"a.mp3","text":"hi","seed":2}"#;
        std::fs::write(dir.join(RECORD), old).unwrap();
        let s = &list(t.path())[0];
        assert!(s.recording.is_none() && s.drawn.is_none());
    }

    #[test]
    fn recordings_and_drawings_keep_their_facts() {
        let t = tempfile::tempdir().unwrap();
        let mut s = sheet(Kind::Ask, "barn", 5);
        s.recording = Some(Recording {
            length_ms: 134_000,
            bytes: 2_100_000,
            parts: vec![Part {
                at_ms: 0,
                text: "Right, this is the barn.".into(),
            }],
            peaks: vec![0, 40, 100],
        });
        s.drawn = Some(Drawn {
            prompt: "a scout on the canyon rim".into(),
            path: "/home/me/Pictures/Wilco/scout.png".into(),
            steps: 8,
        });
        let id = save(t.path(), &s, &[]).unwrap();
        let back = list(t.path()).remove(0);
        assert_eq!(back, Sheet { id, ..s });
    }

    #[test]
    fn saved_sheets_list_newest_first_with_their_files() {
        let t = tempfile::tempdir().unwrap();
        let png: &[u8] = b"\x89PNG fake";
        save(t.path(), &sheet(Kind::Ask, "old", 100), &[]).unwrap();
        let id = save(
            t.path(),
            &sheet(Kind::Draw, "a fox", 300),
            &[("picture.png", png)],
        )
        .unwrap();
        save(t.path(), &sheet(Kind::Speak, "middle", 200), &[]).unwrap();
        let all = list(t.path());
        let titles: Vec<&str> = all.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["a fox", "middle", "old"]);
        assert_eq!(all[0].id, id);
        assert_eq!(all[0].files, ["picture.png"]);
        assert_eq!(file(t.path(), &id, "picture.png").unwrap(), png);
    }

    #[test]
    fn a_sheet_never_lands_in_a_folder_that_exists() {
        let t = tempfile::tempdir().unwrap();
        let a = save(t.path(), &sheet(Kind::Ask, "first", 1), &[]).unwrap();
        let b = save(t.path(), &sheet(Kind::Ask, "second", 1), &[]).unwrap();
        assert_ne!(a, b);
        let mut titles: Vec<String> = list(t.path()).into_iter().map(|s| s.title).collect();
        titles.sort();
        assert_eq!(titles, ["first", "second"]);
    }

    #[test]
    fn a_listen_sheet_keeps_the_words_never_the_recording() {
        let t = tempfile::tempdir().unwrap();
        let mut s = sheet(Kind::Listen, "From the microphone", 1);
        assert!(save(t.path(), &s, &[("recording.wav", b"RIFF")]).is_err());
        assert!(
            list(t.path()).is_empty(),
            "nothing is left of the refused sheet"
        );
        s.text = "hello there".into();
        let id = save(t.path(), &s, &[]).unwrap();
        let inside: Vec<_> = std::fs::read_dir(t.path().join(&id))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(inside, ["sheet.json"]);
        assert_eq!(list(t.path())[0].text, "hello there");
    }

    #[test]
    fn a_conversation_that_goes_on_stays_one_sheet() {
        let t = tempfile::tempdir().unwrap();
        let mut s = sheet(Kind::Ask, "Why?", 1);
        s.turns = vec![("user".into(), "Why?".into())];
        let id = save(t.path(), &s, &[]).unwrap();
        s.turns.push(("assistant".into(), "Because.".into()));
        update(t.path(), &id, &s).unwrap();
        let all = list(t.path());
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].turns.len(), 2);
        assert!(update(t.path(), "no-such-sheet", &s).is_err());
    }

    #[test]
    fn delete_removes_the_folder_and_only_ours() {
        let t = tempfile::tempdir().unwrap();
        let id = save(t.path(), &sheet(Kind::Ask, "x", 1), &[]).unwrap();
        std::fs::write(t.path().join("keep.txt"), "mine").unwrap();
        for bad in ["", "..", "../x", "a/b", "keep.txt", ".hidden"] {
            assert!(delete(t.path(), bad).is_err(), "{bad}");
        }
        delete(t.path(), &id).unwrap();
        assert!(!t.path().join(&id).exists());
        assert!(t.path().join("keep.txt").exists());
        assert!(list(t.path()).is_empty());
    }

    #[test]
    fn only_a_sheets_own_files_can_be_read() {
        let t = tempfile::tempdir().unwrap();
        let id = save(t.path(), &sheet(Kind::Ask, "x", 1), &[]).unwrap();
        for bad in ["../x", "/etc/passwd", "sheet.json", ""] {
            assert!(file(t.path(), &id, bad).is_err(), "{bad}");
        }
        assert!(save(t.path(), &sheet(Kind::Draw, "x", 1), &[("../up.png", b"x")]).is_err());
    }

    #[test]
    fn old_sheets_load_without_steps() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("old")).unwrap();
        std::fs::write(
            t.path().join("old/sheet.json"),
            r#"{"kind":"ask","title":"Hi","created":1,"prompt":"Hi","seed":2,"turns":[["user","Hi"]]}"#,
        )
        .unwrap();
        let all = list(t.path());
        assert_eq!(all.len(), 1);
        assert!(all[0].steps.is_empty() && all[0].attached.is_empty());
        assert_eq!(all[0].turns.len(), 1);
    }

    #[test]
    fn a_file_is_added_by_path_and_never_over_one() {
        let t = tempfile::tempdir().unwrap();
        let id = save(t.path(), &sheet(Kind::Workshop, "job", 1), &[]).unwrap();
        let log = t.path().join("commands.log.src");
        // a log bigger than any one read: copied in pieces, never held whole
        let big = "$ cargo build\n".repeat(400_000);
        std::fs::write(&log, &big).unwrap();
        add_file_from(t.path(), &id, "commands.log", &log).unwrap();
        assert_eq!(file(t.path(), &id, "commands.log").unwrap(), big.as_bytes());
        assert!(add_file_from(t.path(), &id, "commands.log", &log).is_err());
        assert!(add_file_from(t.path(), &id, "../x", &log).is_err());
        assert!(add_file_from(t.path(), &id, RECORD, &log).is_err());
    }

    #[test]
    fn old_sheets_still_load() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("old")).unwrap();
        std::fs::write(
            t.path().join("old/sheet.json"),
            r#"{"kind":"ask","title":"Hi","created":1,"prompt":"Hi","seed":2,
               "steps":[{"tool":"doc","text":"Read","ms":3,"failed":false}]}"#,
        )
        .unwrap();
        let s = list(t.path()).remove(0);
        assert!(s.workshop.is_none());
        assert_eq!(
            (s.steps[0].note.as_ref(), s.steps[0].file.as_ref()),
            (None, None)
        );
    }

    #[test]
    fn workshop_sheet_round_trips() {
        use crate::workshop::event::Changed;
        use crate::workshop::ledger::End;
        use crate::workshop::paths::Mode;
        let t = tempfile::tempdir().unwrap();
        let mut s = sheet(Kind::Workshop, "Fix the invoice total", 1);
        s.steps = vec![StepRecord {
            tool: "pen".into(),
            text: "Edited src/total.rs".into(),
            ms: 40,
            failed: false,
            note: Some("Edited src/total.rs".into()),
            file: Some("step-0.diff".into()),
        }];
        s.workshop = Some(ShopRecord {
            project: "~/projects/linia-invoices".into(),
            name: "linia-invoices".into(),
            mode: Mode::Risky,
            job: "20261218-120000-abcd".into(),
            ended: Some(End::Committed {
                hash: "3f2a91c".into(),
                message: "Fix the total".into(),
            }),
            files: vec![Changed {
                path: "src/total.rs".into(),
                added: 2,
                removed: 1,
                binary: false,
                job: true,
                you: false,
            }],
            commands: 2,
            tests: Some("4 passed".into()),
            asked: 1,
            left_out: vec!["target isn't copied back.".into()],
            more_files: 0,
            project_id: "linia-invoices-3f2a91c0d1e2".into(),
        });
        let id = save(t.path(), &s, &[("step-0.diff", b"+x")]).unwrap();
        let back = read(t.path(), &id).unwrap();
        assert_eq!(back.kind, Kind::Workshop);
        assert_eq!((&back.steps, &back.workshop), (&s.steps, &s.workshop));
        let raw = std::fs::read_to_string(t.path().join(&id).join(RECORD)).unwrap();
        assert!(raw.contains("\"kind\": \"workshop\""), "{raw}");
    }

    #[test]
    fn steps_and_attached_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let mut s = sheet(Kind::Ask, "When can I leave?", 1);
        s.steps = vec![StepRecord {
            tool: "doc".into(),
            text: "Reading lease-2026.pdf, pages 4 to 6".into(),
            ms: 1200,
            failed: false,
            note: None,
            file: None,
        }];
        s.attached = vec![Attached {
            name: "lease-2026.pdf".into(),
            kind: "document".into(),
            from: "/home/linia/lease-2026.pdf".into(),
            pages: 14,
            paged: true,
            words: 0,
            text_file: "attached-1.txt".into(),
        }];
        let id = save(t.path(), &s, &[]).unwrap();
        add_file(t.path(), &id, "attached-1.txt", b"The lease ends in March.").unwrap();
        let back = list(t.path()).remove(0);
        assert_eq!((back.steps, back.attached), (s.steps, s.attached));
        assert_eq!(
            file(t.path(), &id, "attached-1.txt").unwrap(),
            b"The lease ends in March."
        );
        delete(t.path(), &id).unwrap();
        assert!(!t.path().join(&id).exists(), "its text goes with it");
    }

    #[test]
    fn a_broken_folder_is_skipped() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("empty")).unwrap();
        std::fs::create_dir(t.path().join("bad")).unwrap();
        std::fs::write(t.path().join("bad/sheet.json"), "{").unwrap();
        save(t.path(), &sheet(Kind::Ask, "good", 1), &[]).unwrap();
        assert_eq!(list(t.path()).len(), 1);
    }

    #[test]
    fn the_title_is_the_first_line_kept_short() {
        assert_eq!(
            Sheet::new(Kind::Ask, "\n  Hi there \nmore").title,
            "Hi there"
        );
        let long = "word ".repeat(40);
        let t = Sheet::new(Kind::Ask, &long).title;
        assert!(t.ends_with('…') && t.chars().count() == 81, "{t}");
    }
}
