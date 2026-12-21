//! Reading documents the person drops in: text, PDF (through poppler, or in Rust where it is
//! missing) and Word files.
//! Files are untrusted: sizes, text and run time are bounded, nothing in them is run,
//! and every refusal is said in plain words.
use quick_xml::events::Event;
use quick_xml::Reader;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const BATCH: u32 = 20;
const PART: usize = 3_000;
const STOPPED: &str = "Stopped.";

const TOO_BIG: &str = "This file is over 20 MB.";
const EMPTY: &str = "This file is empty.";
const UNKNOWN: &str = "Wilco reads .txt, .md, .pdf and .docx files.";
const SCAN: &str = "This PDF is pictures of pages. Wilco cannot read those yet.";
const LOCKED: &str = "This PDF is locked with a password.";
const NO_COPY: &str = "This PDF does not allow its text to be copied.";
const BROKEN_PDF: &str = "This PDF could not be read.";
const BROKEN_DOCX: &str = "This Word file could not be read.";
const TOO_MUCH: &str = "This file has more text than Wilco can read.";
const TOO_LONG: &str = "Reading this file took too long.";
const CANT_READ: &str = "Wilco could not read this file.";
const NOT_A_FILE: &str = "Wilco reads files, not folders or devices.";

/// What one read may use. The defaults are the product limits; tests use small ones.
pub struct Limits {
    /// Largest text or Word file, and largest document.xml, in bytes.
    pub file: u64,
    /// Most text out of one document, in bytes (PDF layout whitespace counts).
    pub text: usize,
    pub pages: u32,
    /// Time for the whole read, all poppler calls together.
    pub time: Duration,
    /// Address space each poppler process may use, in bytes.
    pub mem: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            file: 20 << 20,
            text: 20 << 20,
            pages: 2_000,
            time: Duration::from_secs(60),
            mem: 3 << 30,
        }
    }
}

pub struct Doc {
    pub name: String,
    pub path: PathBuf,
    /// PDF: each entry is a page, cited "p. N". Otherwise each is a part, cited "part N".
    pub paged: bool,
    pub pages: Vec<String>,
}

/// A file name that is safe to show: no control or direction-changing characters, at most 80 characters.
pub fn clean_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|&c| !c.is_control() && !invisible(c))
        .collect();
    if s.chars().count() <= 80 {
        s
    } else {
        s.chars().take(79).chain(std::iter::once('…')).collect()
    }
}

/// A format character (Unicode Cf): direction marks and overrides, zero-width ones and
/// the like, which change what text looks like without being seen.
pub fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{0600}'..='\u{0605}' | '\u{061C}' | '\u{06DD}' | '\u{070F}'
        | '\u{0890}'..='\u{0891}' | '\u{08E2}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}'
        | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{110BD}' | '\u{110CD}'
        | '\u{13430}'..='\u{1343F}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0001}' | '\u{E0020}'..='\u{E007F}')
}

pub fn read(
    path: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u32, u32),
) -> Result<Doc, String> {
    read_with(path, stop, progress, &Limits::default())
}

/// Kind comes from the file's first bytes. A name that claims .docx or .pdf must also be one.
pub fn read_with(
    path: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u32, u32),
    lim: &Limits,
) -> Result<Doc, String> {
    read_using(path, stop, progress, lim, poppler_here())
}

/// Poppler is used only when both of its tools are there.
pub fn poppler_here() -> bool {
    poppler_in(&std::env::var_os("PATH").unwrap_or_default())
}

fn poppler_in(path: &OsStr) -> bool {
    ["pdfinfo", "pdftotext"]
        .iter()
        .all(|t| crate::distro::on_path_in(t, path))
}

/// [`read_with`], with whether poppler is there given: PDFs go through it when it is, else
/// through the Rust reader.
pub fn read_using(
    path: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u32, u32),
    lim: &Limits,
    poppler: bool,
) -> Result<Doc, String> {
    let deadline = Instant::now() + lim.time;
    let name = clean_name(&path.file_name().unwrap_or_default().to_string_lossy());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    // O_NONBLOCK so a FIFO cannot hang the open; only the opened file is judged and read from here on
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NONBLOCK);
    }
    let mut f = o
        .open(path)
        .map_err(|_| "Wilco could not open this file.".to_string())?;
    let meta = f.metadata().map_err(|_| CANT_READ.to_string())?;
    if !meta.is_file() {
        return Err(NOT_A_FILE.into());
    }
    let len = meta.len();
    if len == 0 {
        return Err(EMPTY.into());
    }
    let mut head = Vec::new();
    (&mut f)
        .take(8192)
        .read_to_end(&mut head)
        .map_err(|_| CANT_READ.to_string())?;
    let (paged, pages) = if head.starts_with(b"%PDF-") {
        if ext == "docx" {
            return Err("This file is named .docx but is a PDF. Give it a .pdf name.".into());
        }
        if poppler {
            // poppler opens the very file checked above, not whatever the path names by then
            #[cfg(target_os = "linux")]
            let same = {
                use std::os::fd::AsRawFd;
                PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), f.as_raw_fd()))
            };
            // shortcut: no /proc here, so poppler reads the path again; a file swapped in between
            // is read instead. Upgrade with the pdftotext helper, which reads the open file.
            #[cfg(not(target_os = "linux"))]
            let same = path.to_path_buf();
            (true, read_pdf(&same, stop, progress, lim, deadline)?)
        } else {
            if len > lim.file {
                return Err(TOO_BIG.into());
            }
            let mut bytes = head;
            bytes.extend(bounded(
                &mut f,
                lim.file.saturating_sub(bytes.len() as u64),
            )?);
            (true, read_pdf_rust(bytes, stop, progress, lim, deadline)?)
        }
    } else if head.starts_with(b"PK\x03\x04") {
        if len > lim.file {
            return Err(TOO_BIG.into());
        }
        (false, split(&read_docx(f, lim)?, PART))
    } else if ext == "docx" {
        return Err("This file is named .docx but is not a Word file.".into());
    } else if head.contains(&0) {
        return Err(UNKNOWN.into());
    } else {
        if len > lim.file {
            return Err(TOO_BIG.into());
        }
        let mut raw = head;
        raw.extend(bounded(&mut f, lim.file.saturating_sub(raw.len() as u64))?);
        if raw.contains(&0) {
            return Err(UNKNOWN.into());
        }
        let text = String::from_utf8_lossy(&raw).replace("\r\n", "\n");
        (false, split(&text, PART))
    };
    if pages.iter().all(|p| p.trim().is_empty()) {
        return Err(EMPTY.into());
    }
    Ok(Doc {
        name,
        path: path.to_path_buf(),
        paged,
        pages,
    })
}

/// Reads at most `limit` bytes; a reader with more (or a lying declared size) is "too big".
fn bounded(r: impl Read, limit: u64) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    r.take(limit + 1)
        .read_to_end(&mut v)
        .map_err(|_| CANT_READ.to_string())?;
    if v.len() as u64 > limit {
        return Err(TOO_BIG.into());
    }
    Ok(v)
}

/// Parts of at most `size` characters, cut at paragraph breaks (or at a space inside a very long one).
pub(crate) fn split(text: &str, size: usize) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0;
    for para in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let mut rest = para;
        loop {
            let n = rest.chars().count();
            if n <= size {
                if cur_len > 0 && cur_len + 2 + n > size {
                    parts.push(std::mem::take(&mut cur));
                    cur_len = 0;
                }
                if cur_len > 0 {
                    cur.push_str("\n\n");
                    cur_len += 2;
                }
                cur.push_str(rest);
                cur_len += n;
                break;
            }
            // a paragraph longer than a part: cut at the last space in the window
            let window = rest.char_indices().nth(size).map_or(rest.len(), |(i, _)| i);
            let cut = rest[..window]
                .rfind(char::is_whitespace)
                .filter(|&i| i > 0)
                .unwrap_or(window);
            if cur_len > 0 {
                parts.push(std::mem::take(&mut cur));
                cur_len = 0;
            }
            parts.push(rest[..cut].trim_end().to_string());
            rest = rest[cut..].trim_start();
            if rest.is_empty() {
                break;
            }
        }
    }
    if cur_len > 0 {
        parts.push(cur);
    }
    parts
}

fn read_docx(f: std::fs::File, lim: &Limits) -> Result<String, String> {
    let mut zip = zip::ZipArchive::new(f).map_err(|_| UNKNOWN.to_string())?;
    // looked up by exact name only: nothing is ever extracted to disk, so paths in the zip cannot matter
    let entry = zip
        .by_name("word/document.xml")
        .map_err(|_| UNKNOWN.to_string())?;
    docx_text(&bounded(entry, lim.file)?, lim.text)
}

/// Paragraphs of a document.xml. Prefix `w:` is assumed (what Word and LibreOffice write).
fn docx_text(xml: &[u8], max: usize) -> Result<String, String> {
    let mut rd = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut out = String::new();
    // open paragraphs, innermost last: a text box holds paragraphs inside a paragraph
    let mut paras: Vec<String> = Vec::new();
    let (mut cell, mut row) = (Vec::<String>::new(), Vec::<String>::new());
    let (mut in_t, mut depth) = (false, 0u32);
    let push = |out: &mut String, s: &str| {
        if !s.trim().is_empty() {
            out.push_str(s);
            out.push_str("\n\n");
        }
    };
    loop {
        match rd
            .read_event_into(&mut buf)
            .map_err(|_| BROKEN_DOCX.to_string())?
        {
            Event::Eof => break,
            Event::Start(e) => match e.name().as_ref() {
                "w:p" => paras.push(String::new()),
                "w:t" => in_t = true,
                "w:tbl" => depth += 1,
                "w:tr" if depth == 1 => row.clear(),
                "w:tc" if depth == 1 => cell.clear(),
                "w:tab" => paras.last_mut().map_or((), |p| p.push('\t')),
                "w:br" => paras.last_mut().map_or((), |p| p.push('\n')),
                _ => {}
            },
            Event::Empty(e) => match e.name().as_ref() {
                "w:tab" => paras.last_mut().map_or((), |p| p.push('\t')),
                "w:br" => paras.last_mut().map_or((), |p| p.push('\n')),
                _ => {}
            },
            Event::End(e) => match e.name().as_ref() {
                "w:t" => in_t = false,
                "w:p" => {
                    let p = paras.pop().unwrap_or_default();
                    if depth == 0 {
                        push(&mut out, &p);
                    } else {
                        cell.push(p);
                    }
                }
                "w:tc" if depth == 1 => row.push(cell.join(" ").trim().to_string()),
                "w:tr" if depth == 1 => push(&mut out, &row.join("\t")),
                "w:tbl" => depth = depth.saturating_sub(1),
                _ => {}
            },
            Event::Text(t) if in_t => paras.last_mut().map_or((), |p| p.push_str(&t)),
            Event::GeneralRef(r) if in_t => {
                let c = match r.resolve_char_ref() {
                    Ok(Some(c)) => Some(c),
                    _ => match &*r {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        _ => None,
                    },
                };
                if let (Some(c), Some(p)) = (c, paras.last_mut()) {
                    p.push(c);
                }
            }
            _ => {}
        }
        if out.len() > max {
            return Err(TOO_MUCH.into());
        }
        buf.clear();
    }
    Ok(out)
}

/// The pages of one pdftotext answer: one form feed after each. Anything else (a stray form feed
/// in the text) cannot be trusted to keep page numbers right.
fn pages_of(text: &str, n: usize) -> Option<Vec<String>> {
    let mut got: Vec<&str> = text.split('\x0c').collect();
    got.pop(); // after the last form feed
    (got.len() == n).then(|| got.into_iter().map(String::from).collect())
}

/// The last line of pdfinfo starting with `key`: metadata lines come first, poppler's own after.
fn field<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    info.lines()
        .filter_map(|l| l.strip_prefix(key))
        .map(str::trim)
        .next_back()
}

fn read_pdf(
    file: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u32, u32),
    lim: &Limits,
    deadline: Instant,
) -> Result<Vec<String>, String> {
    let mut c = crate::platform::process::command("pdfinfo");
    c.arg(file);
    let info = run(c, None, stop, deadline, 1 << 20, lim.mem)?;
    let info = String::from_utf8_lossy(&info).into_owned();
    if field(&info, "Encrypted:").is_some_and(|e| e.contains("copy:no")) {
        return Err(NO_COPY.into());
    }
    let total: u32 = field(&info, "Pages:")
        .and_then(|p| p.parse().ok())
        .ok_or(BROKEN_PDF)?;
    if total == 0 {
        return Err(EMPTY.into());
    }
    if total > lim.pages {
        return Err(format!("This PDF has more than {} pages.", lim.pages));
    }
    // one budget for the whole document, not for each batch
    let mut budget = lim.text;
    let mut grab = |f: u32, l: u32| -> Result<String, String> {
        let (f, l) = (f.to_string(), l.to_string());
        let mut c = crate::platform::process::command("pdftotext");
        c.args(["-layout", "-f", &f, "-l", &l]).arg(file).arg("-");
        let out = run(c, None, stop, deadline, budget, lim.mem)?;
        budget -= out.len();
        Ok(String::from_utf8_lossy(&out).into_owned())
    };
    let (mut pages, mut chars) = (Vec::<String>::new(), 0usize);
    let mut first = 1;
    while first <= total {
        let last = (first + BATCH - 1).min(total);
        let text = grab(first, last)?;
        let got = match pages_of(&text, (last - first + 1) as usize) {
            Some(g) => g,
            // page numbers matter more than speed: ask one page at a time
            None => (first..=last)
                .map(|p| grab(p, p).map(|t| t.replace('\x0c', "")))
                .collect::<Result<_, _>>()?,
        };
        chars += got
            .iter()
            .map(|p| p.chars().filter(|c| !c.is_whitespace()).count())
            .sum::<usize>();
        pages.extend(got);
        progress(last, total);
        first = last + 1;
    }
    if chars < 20 * total as usize {
        return Err(SCAN.into());
    }
    Ok(pages)
}

/// A PDF read without poppler, with the same refusals and limits. The parsing runs in a child
/// process (this program's hidden `read-pdf` verb) with the same address-space cap poppler gets,
/// so a crafted file can crash only the child; `stop` and the deadline kill it.
// the cap is RLIMIT_AS on Unix and a Job memory limit on Windows, both set in `run`
fn read_pdf_rust(
    bytes: Vec<u8>,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u32, u32),
    lim: &Limits,
    deadline: Instant,
) -> Result<Vec<String>, String> {
    let me = std::env::current_exe().map_err(|_| CANT_READ.to_string())?;
    let mut cmd = crate::platform::process::command(me);
    // The extra arguments let a test binary answer too (it runs its `pdf_child` test); the real
    // program looks only at the first.
    cmd.args(["read-pdf", "--exact", "pdf_child", "--nocapture"])
        .env(CHILD_ENV, format!("{},{}", lim.pages, lim.text));
    // JSON can spell a control character in six bytes
    let out = run(
        cmd,
        Some(bytes),
        stop,
        deadline,
        lim.text * 6 + 65536,
        lim.mem,
    )?;
    let out = String::from_utf8_lossy(&out);
    let line = result_line(&out).ok_or(BROKEN_PDF)?;
    let v: serde_json::Value = serde_json::from_str(line).map_err(|_| BROKEN_PDF.to_string())?;
    if let Some(e) = v.get("err").and_then(|e| e.as_str()) {
        return Err(e.to_string());
    }
    let pages: Vec<String> = serde_json::from_value(v["pages"].clone()).map_err(|_| BROKEN_PDF)?;
    let total = pages.len() as u32;
    progress(total, total);
    // a slow progress callback counts against the time, as poppler's next call would
    if Instant::now() >= deadline {
        return Err(TOO_LONG.into());
    }
    Ok(pages)
}

const CHILD_ENV: &str = "WILCO_READ_PDF";
const CHILD_MARK: &str = "WILCO-PDF ";

/// The child's answer: the last marked line (the child also moves stray prints off its answer fd).
fn result_line(out: &str) -> Option<&str> {
    out.lines().rev().find_map(|l| l.strip_prefix(CHILD_MARK))
}

/// The `read-pdf` child: the PDF on stdin, one line `WILCO-PDF {json}` on stdout, then exit.
pub fn pdf_child() -> ! {
    use std::io::Write;
    // The answer goes out on a private copy of stdout; fd 1 then points at stderr, so nothing
    // the parsing libraries print can look like an answer.
    // SAFETY: dup and dup2 on the standard descriptors; the copy is owned by the File.
    #[cfg(unix)]
    let mut answer = unsafe {
        use std::os::fd::FromRawFd;
        let fd = libc::dup(1);
        if fd < 0 || libc::dup2(2, 1) < 0 {
            std::process::exit(1);
        }
        std::fs::File::from_raw_fd(fd)
    };
    // shortcut: on Windows the answer shares stdout with the libraries' prints; the parent takes the
    // last marked line, so only a print that mimics the mark could confuse it. Upgrade with a handle dup.
    #[cfg(not(unix))]
    let mut answer = std::io::stdout();
    let mut bytes = Vec::new();
    let _ = std::io::stdin().lock().read_to_end(&mut bytes);
    let (pages, text) = std::env::var(CHILD_ENV)
        .ok()
        .and_then(|v| {
            let (a, b) = v.split_once(',')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or((Limits::default().pages, Limits::default().text));
    let v = match extract(&bytes, pages, text) {
        Ok(p) => serde_json::json!({ "pages": p }),
        Err(e) => serde_json::json!({ "err": e }),
    };
    let _ = writeln!(answer, "{CHILD_MARK}{v}");
    let _ = answer.flush();
    std::process::exit(0)
}

/// For a test binary's `pdf_child` test: becomes the reader when `read_pdf_rust` started this
/// binary as one, and does nothing in an ordinary test run.
pub fn pdf_child_if_asked() {
    if std::env::var_os(CHILD_ENV).is_some() {
        pdf_child();
    }
}

/// `'` is "next line, then show" and `"` is "set spacing, next line, then show": spelled out
/// with operators pdf-extract knows. True when anything changed.
fn expand_quotes(ops: &mut Vec<lopdf::content::Operation>) -> bool {
    use lopdf::content::Operation;
    if !ops.iter().any(|o| o.operator == "'" || o.operator == "\"") {
        return false;
    }
    let mut out = Vec::with_capacity(ops.len() + 8);
    for op in ops.drain(..) {
        match (op.operator.as_str(), op.operands.as_slice()) {
            ("'", [text]) => {
                out.push(Operation::new("T*", vec![]));
                out.push(Operation::new("Tj", vec![text.clone()]));
            }
            ("\"", [word, chars, text]) => {
                out.push(Operation::new("Tw", vec![word.clone()]));
                out.push(Operation::new("Tc", vec![chars.clone()]));
                out.push(Operation::new("T*", vec![]));
                out.push(Operation::new("Tj", vec![text.clone()]));
            }
            _ => out.push(op),
        }
    }
    *ops = out;
    true
}

/// The checks and the text, in the order poppler's path makes them.
fn extract(bytes: &[u8], max_pages: u32, max_text: usize) -> Result<Vec<String>, String> {
    let mut doc = lopdf::Document::load_mem(bytes).map_err(|e| {
        if e.to_string().to_lowercase().contains("password") {
            LOCKED.to_string()
        } else {
            BROKEN_PDF.to_string()
        }
    })?;
    // load opened it with the empty password, which drops /Encrypt: the permissions are kept in
    // the state. /P bit 5 (value 16) is "copy text".
    if let Some(st) = &doc.encryption_state {
        if st.permissions().bits() & 16 == 0 {
            return Err(NO_COPY.into());
        }
    }
    // still encrypted: the empty password did not open it
    if doc.is_encrypted() {
        return Err(LOCKED.into());
    }
    let total = doc.get_pages().len() as u32;
    if total == 0 {
        return Err(EMPTY.into());
    }
    if total > max_pages {
        return Err(format!("This PDF has more than {max_pages} pages."));
    }
    // pdf-extract drops text shown with the ' and " operators: say them as T* and Tj first
    for id in doc.get_pages().into_values() {
        if let Ok(mut content) = doc.get_and_decode_page_content(id) {
            if expand_quotes(&mut content.operations) {
                if let Ok(fixed) = content.encode() {
                    let _ = doc.change_page_content(id, fixed);
                }
            }
        }
    }
    let pages = (1..=total)
        .map(|n| {
            let mut text = String::new();
            let mut out = pdf_extract::PlainTextOutput::new(&mut text);
            pdf_extract::output_doc_page(&doc, &mut out, n).map_err(|_| BROKEN_PDF.to_string())?;
            Ok(text)
        })
        .collect::<Result<Vec<String>, String>>()?;
    if pages.iter().map(String::len).sum::<usize>() > max_text {
        return Err(TOO_MUCH.into());
    }
    let letters: usize = pages
        .iter()
        .map(|p| p.chars().filter(|c| !c.is_whitespace()).count())
        .sum();
    if letters < 20 * pages.len().max(1) {
        return Err(SCAN.into());
    }
    Ok(pages)
}

/// Whether `run` bounds the helper's memory. macOS refuses RLIMIT_AS (and RLIMIT_DATA) at spawn
/// with EINVAL, as the workshop found, so there only the deadline and the output cap hold it.
/// shortcut: a memory bomb on a Mac runs until the deadline; cap it inside the reader if that matters
#[cfg(any(unix, test))]
const MEM_CAPPED: bool = !cfg!(target_os = "macos");

/// Runs a helper program (poppler's tools, or this program as the PDF reader), feeding it `input`
/// if given and killing it when `stop` is raised, at `deadline`, or when it
/// prints more than `cap` bytes. `mem` bounds its address space. Returns its output.
fn run(
    mut cmd: Command,
    input: Option<Vec<u8>>,
    stop: &AtomicBool,
    deadline: Instant,
    cap: usize,
    mem: u64,
) -> Result<Vec<u8>, String> {
    if stop.load(Ordering::SeqCst) {
        return Err(STOPPED.into());
    }
    if Instant::now() >= deadline {
        return Err(TOO_LONG.into());
    }
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    // SAFETY: setrlimit is async-signal-safe; a crafted file cannot make poppler eat all memory
    #[cfg(unix)]
    if MEM_CAPPED {
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(move || {
                let l = libc::rlimit {
                    rlim_cur: mem,
                    rlim_max: mem,
                };
                if libc::setrlimit(libc::RLIMIT_AS, &l) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    // a missing tool never gets here: PDFs only go to poppler when it is on PATH
    let mut child = crate::router::spawn_tied(&mut cmd).map_err(|_| CANT_READ.to_string())?;
    // the same bound on Windows: a job that holds the child's memory, gone with it.
    // shortcut: the child runs unbounded until it is added, a moment after it starts; upgrade to a
    // suspended start if that moment matters.
    #[cfg(windows)]
    let _job = {
        let job = crate::platform::job::Job::new(true, Some(mem), None);
        match job.and_then(|j| j.add(&child).map(|_| j)) {
            Ok(j) => j,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CANT_READ.into());
            }
        }
    };
    if let Some(bytes) = input {
        let mut si = child.stdin.take().expect("piped");
        // a child that dies early closes the pipe: the exit status says what happened
        std::thread::spawn(move || {
            let _ = std::io::Write::write_all(&mut si, &bytes);
        });
    }
    let mut so = child.stdout.take().expect("piped");
    let mut se = child.stderr.take().expect("piped");
    let over = std::sync::Arc::new(AtomicBool::new(false));
    let over_w = over.clone();
    let out_t = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = (&mut so).take(cap as u64 + 1).read_to_end(&mut v);
        over_w.store(v.len() > cap, Ordering::SeqCst);
        v
    });
    let err_t = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = (&mut se).take(64 * 1024).read_to_end(&mut v);
        let _ = std::io::copy(&mut se, &mut std::io::sink());
        v
    });
    let kill = |child: &mut std::process::Child, why: &str| {
        let _ = child.kill();
        let _ = child.wait();
        Err::<(), String>(why.into())
    };
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|_| CANT_READ.to_string())? {
            break s;
        }
        if stop.load(Ordering::SeqCst) {
            kill(&mut child, STOPPED)?;
        }
        if Instant::now() >= deadline {
            kill(&mut child, TOO_LONG)?;
        }
        if over.load(Ordering::SeqCst) {
            kill(&mut child, TOO_MUCH)?;
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    let out = out_t.join().unwrap_or_default();
    let err = String::from_utf8_lossy(&err_t.join().unwrap_or_default()).to_lowercase();
    if over.load(Ordering::SeqCst) {
        return Err(TOO_MUCH.into());
    }
    if status.success() {
        return Ok(out);
    }
    Err(if err.contains("password") {
        LOCKED
    } else if err.contains("copying") {
        NO_COPY
    } else {
        BROKEN_PDF
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fx(n: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/docs")
            .join(n)
    }
    thread_local! {
        /// Which PDF reader this test runs: poppler (true) or the Rust one (false).
        static MODE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    /// Runs `f` once through the Rust reader and, where poppler is installed, once through poppler.
    fn both(f: impl Fn()) {
        let modes: &[bool] = if poppler_here() {
            &[false, true]
        } else {
            &[false]
        };
        for &m in modes {
            MODE.with(|c| c.set(m));
            f();
        }
    }
    fn go(p: &Path) -> Result<Doc, String> {
        read_using(
            p,
            &AtomicBool::new(false),
            &mut |_, _| {},
            &Limits::default(),
            MODE.with(|c| c.get()),
        )
    }
    fn tmp(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        (d, p)
    }
    /// A plain PDF of `n` pages, each saying "page k of Linia".
    fn pdf(n: usize) -> Vec<u8> {
        let mut o: Vec<String> = vec!["<< /Type /Catalog /Pages 2 0 R >>".into()];
        let kids: String = (0..n).map(|i| format!("{} 0 R ", 4 + 2 * i)).collect();
        o.push(format!("<< /Type /Pages /Kids [{kids}] /Count {n} >>"));
        o.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
        for i in 0..n {
            o.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>", 5 + 2 * i));
            let t = format!(
                "BT /F1 12 Tf 20 200 Td (page {} of Linia, the harbour lease) Tj ET",
                i + 1
            );
            o.push(format!("<< /Length {} >>\nstream\n{t}\nendstream", t.len()));
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut at = vec![];
        for (i, b) in o.iter().enumerate() {
            at.push(out.len());
            out.extend(format!("{} 0 obj\n{b}\nendobj\n", i + 1).bytes());
        }
        let x = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", o.len() + 1).bytes());
        for a in at {
            out.extend(format!("{a:010} 00000 n \n").bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n",
                o.len() + 1
            )
            .bytes(),
        );
        out
    }

    fn pdf_file(name: &str) -> Vec<u8> {
        std::fs::read(fx(name)).unwrap()
    }
    fn rust(bytes: &[u8]) -> Result<Vec<String>, String> {
        rust_with(bytes, |_| {})
    }
    fn rust_with(bytes: &[u8], edit: impl FnOnce(&mut Limits)) -> Result<Vec<String>, String> {
        let mut l = Limits::default();
        edit(&mut l);
        read_pdf_rust(
            bytes.to_vec(),
            &AtomicBool::new(false),
            &mut |_, _| {},
            &l,
            Instant::now() + Duration::from_secs(60),
        )
    }

    #[test]
    fn the_rust_reader_keeps_pages_apart() {
        let p = rust(&pdf_file("three-pages.pdf")).unwrap();
        assert_eq!(p.len(), 3);
        assert!(p[1].contains("two months notice"), "{p:?}");
        // that line is shown with the ' operator, which pdf-extract alone drops
        assert!(p[1].contains("Notice given in March"), "{p:?}");
        assert!(p[2].contains("Signed by both sides"), "{p:?}");
    }

    #[test]
    fn the_rust_reader_refuses_what_poppler_refuses() {
        assert_eq!(rust(&pdf_file("locked.pdf")).unwrap_err(), LOCKED);
        assert_eq!(rust(&pdf_file("nocopy.pdf")).unwrap_err(), NO_COPY);
        assert_eq!(rust(&pdf_file("scan.pdf")).unwrap_err(), SCAN);
        assert_eq!(
            rust_with(&pdf_file("three-pages.pdf"), |l| l.pages = 2).unwrap_err(),
            "This PDF has more than 2 pages."
        );
        assert_eq!(rust(b"%PDF-1.4 not really").unwrap_err(), BROKEN_PDF);
    }

    /// pdf_child is how a test binary answers `read_pdf_rust`: see `pdf_child_if_asked`.
    /// Not on a Mac: there is no memory cap there to refuse the bomb (see MEM_CAPPED).
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_decompression_bomb_is_refused_and_we_live() {
        use std::io::Write;
        // 200 MB of spaces, a few hundred KB packed, as a page's content stream
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let block = vec![b' '; 1 << 20];
        for _ in 0..200 {
            z.write_all(&block).unwrap();
        }
        let packed = z.finish().unwrap();
        let mut o: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>".to_vec(),
        ];
        let mut c = format!(
            "<< /Length {} /Filter /FlateDecode >>\nstream\n",
            packed.len()
        )
        .into_bytes();
        c.extend(&packed);
        c.extend(b"\nendstream");
        o.push(c);
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut at = vec![];
        for (i, b) in o.iter().enumerate() {
            at.push(out.len());
            out.extend(format!("{} 0 obj\n", i + 1).bytes());
            out.extend(b);
            out.extend(b"\nendobj\n");
        }
        let x = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", o.len() + 1).bytes());
        for a in at {
            out.extend(format!("{a:010} 00000 n \n").bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n",
                o.len() + 1
            )
            .bytes(),
        );
        // controls: the child starts fine under the small cap, and the bomb is only refused
        // because of it
        assert!(rust_with(&pdf_file("three-pages.pdf"), |l| l.mem = 128 << 20).is_ok());
        let free = rust_with(&out, |_| {});
        assert!(free.is_ok() || free == Err(SCAN.to_string()), "{free:?}");
        assert_eq!(
            rust_with(&out, |l| l.mem = 128 << 20).unwrap_err(),
            BROKEN_PDF
        );
        // and this process is still here to say so
    }

    #[test]
    fn the_last_marked_line_is_the_answer() {
        let out = "WILCO-PDF {\"pages\":[\"fake\"]}\nnoise\nWILCO-PDF {\"pages\":[\"real\"]}\n";
        assert_eq!(result_line(out), Some("{\"pages\":[\"real\"]}"));
        assert_eq!(result_line("nothing here"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_reader_that_crashes_is_a_broken_pdf() {
        let mut c = Command::new("sh");
        c.args(["-c", "echo boom >&2; exit 101"]);
        let got = run(
            c,
            None,
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(10),
            1 << 20,
            3 << 30,
        );
        assert_eq!(got.unwrap_err(), BROKEN_PDF);
    }

    #[cfg(unix)]
    #[test]
    fn poppler_needs_both_tools() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let put = |n: &str| {
            let f = d.path().join(n);
            std::fs::write(&f, "").unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        put("pdfinfo");
        assert!(!poppler_in(d.path().as_os_str()));
        put("pdftotext");
        assert!(poppler_in(d.path().as_os_str()));
    }

    #[test]
    fn the_double_quote_operator_sets_spacing_before_the_line() {
        use lopdf::content::Operation;
        use lopdf::Object::{Integer, String as Str};
        use lopdf::StringFormat::Literal;
        let t = Str(b"hi".to_vec(), Literal);
        let mut ops = vec![Operation::new(
            "\"",
            vec![Integer(2), Integer(1), t.clone()],
        )];
        assert!(expand_quotes(&mut ops));
        let got: Vec<(&str, usize)> = ops
            .iter()
            .map(|o| (o.operator.as_str(), o.operands.len()))
            .collect();
        assert_eq!(got, [("Tw", 1), ("Tc", 1), ("T*", 0), ("Tj", 1)]);
        assert_eq!(ops[0].operands[0], Integer(2)); // word spacing is the first operand
        assert_eq!(ops[1].operands[0], Integer(1));
        assert_eq!(ops[3].operands[0], t);
    }

    #[test]
    fn an_encrypted_pdf_that_allows_copying_is_read() {
        assert_eq!(rust(&pdf_file("open-encrypted.pdf")).unwrap().len(), 3);
    }

    #[test]
    fn the_rust_reader_stops_and_keeps_to_its_time_and_text() {
        let bytes = pdf_file("three-pages.pdf");
        let go = |stop: bool, late: bool, text: usize| {
            let l = Limits {
                text,
                ..Limits::default()
            };
            let at = if late {
                Instant::now() - Duration::from_secs(1)
            } else {
                Instant::now() + Duration::from_secs(60)
            };
            read_pdf_rust(
                bytes.clone(),
                &AtomicBool::new(stop),
                &mut |_, _| {},
                &l,
                at,
            )
        };
        assert_eq!(go(true, false, 1 << 20).unwrap_err(), STOPPED);
        assert_eq!(go(false, true, 1 << 20).unwrap_err(), TOO_LONG);
        assert_eq!(go(false, false, 100).unwrap_err(), TOO_MUCH);
        assert!(go(false, false, 1 << 20).is_ok());
    }

    #[test]
    fn reads_text_and_markdown() {
        let d = go(&fx("notes.txt")).unwrap();
        assert!(!d.paged);
        assert!(d.pages.join("").contains("The ferry leaves at 07:40."));
        assert_eq!(d.name, "notes.txt");
        let (_k, p) = tmp("a.md", b"# Linia\r\n\r\nHello\r\n");
        assert_eq!(go(&p).unwrap().pages, vec!["# Linia\n\nHello"]);
    }

    #[test]
    fn long_text_is_cut_into_parts_at_paragraph_breaks() {
        let para = "word ".repeat(300); // 1,500 chars
        let text = format!("{para}\n\n{para}\n\n{para}\n\n{para}");
        let (_k, p) = tmp("long.txt", text.as_bytes());
        let d = go(&p).unwrap();
        assert_eq!(d.pages.len(), 2);
        assert!(d.pages.iter().all(|p| p.chars().count() <= PART));
        let one = "x ".repeat(5000);
        let (_k, p) = tmp("one.txt", one.as_bytes());
        assert!(go(&p)
            .unwrap()
            .pages
            .iter()
            .all(|p| p.chars().count() <= PART));
    }

    #[test]
    fn bad_utf8_is_replaced() {
        let (_k, p) = tmp("a.txt", b"caf\xe9 au lait");
        assert_eq!(go(&p).unwrap().pages[0], "caf\u{fffd} au lait");
    }

    #[test]
    fn pdf_pages_follow_form_feeds() {
        both(|| {
            let d = go(&fx("three-pages.pdf")).unwrap();
            assert!(d.paged);
            assert_eq!(d.pages.len(), 3);
            assert!(d.pages[1].contains("terminate"));
            assert!(!d.pages[0].contains("terminate"));
        });
    }

    #[test]
    fn progress_counts_pages() {
        let (_k, p) = tmp("big.pdf", &pdf(25));
        let read_as = |poppler| {
            let mut seen = vec![];
            let d = read_using(
                &p,
                &AtomicBool::new(false),
                &mut |a, b| seen.push((a, b)),
                &Limits::default(),
                poppler,
            )
            .unwrap();
            assert_eq!(d.pages.len(), 25);
            assert!(d.pages[24].contains("page 25 of Linia"));
            seen
        };
        // the Rust reader does it in one go
        assert_eq!(read_as(false), vec![(25, 25)]);
        if crate::distro::on_path("pdfinfo") {
            // poppler is asked 20 pages at a time
            assert_eq!(read_as(true), vec![(20, 25), (25, 25)]);
        }
    }

    #[test]
    fn stop_between_batches() {
        // poppler's batches; the Rust reader has none, and stops on its own (tested above)
        if !crate::distro::on_path("pdfinfo") {
            return;
        }
        let (_k, p) = tmp("big.pdf", &pdf(45));
        let stop = AtomicBool::new(false);
        let mut seen = 0;
        let r = read_using(
            &p,
            &stop,
            &mut |_, _| {
                seen += 1;
                stop.store(true, Ordering::SeqCst);
            },
            &Limits::default(),
            true,
        );
        assert_eq!(r.err().as_deref(), Some(STOPPED));
        assert_eq!(seen, 1);
    }

    #[test]
    fn a_scan_says_so() {
        both(|| {
            assert_eq!(go(&fx("scan.pdf")).err().as_deref(), Some(SCAN));
        });
    }

    #[test]
    fn docx_paragraphs_tabs_breaks_and_tables() {
        let d = go(&fx("table.docx")).unwrap();
        assert!(!d.paged);
        assert_eq!(
            d.pages.join(""),
            "Linia lease summary\tdraft\n\nRent is due monthly.\nNotice is two months.\n\nRoom\tSize\n\nKitchen\t12 m2"
        );
    }

    #[test]
    fn docx_entities_and_deleted_text() {
        let xml = br#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>A &amp; B &#65;</w:t><w:delText>gone</w:delText></w:r></w:p></w:body></w:document>"#;
        assert_eq!(docx_text(xml, 1 << 20).unwrap().trim(), "A & B A");
    }

    #[test]
    fn bad_files_say_why() {
        both(|| {
            let (_a, p) = tmp("e.txt", b"");
            assert_eq!(go(&p).err().as_deref(), Some(EMPTY));
            let (_b, p) = tmp("blank.txt", b"  \n\n ");
            assert_eq!(go(&p).err().as_deref(), Some(EMPTY));
            assert_eq!(go(&fx("locked.pdf")).err().as_deref(), Some(LOCKED));
            let (_c, p) = tmp(
                "renamed.docx",
                &std::fs::read(fx("three-pages.pdf")).unwrap(),
            );
            assert!(go(&p).err().unwrap().contains("named .docx but is a PDF"));
            let (_d, p) = tmp("big.txt", &vec![b'a'; 21 * 1024 * 1024]);
            assert_eq!(go(&p).err().as_deref(), Some(TOO_BIG));
            let (_e, p) = tmp("pic.png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
            assert_eq!(go(&p).err().as_deref(), Some(UNKNOWN));
            let (_f, p) = tmp("plain.docx", b"just words");
            assert!(go(&p).err().unwrap().contains("not a Word file"));
            let (_g, p) = tmp("x.zip", &std::fs::read(fx("table.docx")).unwrap()[..40]);
            assert_eq!(go(&p).err().as_deref(), Some(UNKNOWN));
            assert!(go(&fx("missing.txt")).is_err());
        });
    }

    #[test]
    fn a_zip_without_a_document_or_a_bomb_fails_plainly() {
        use std::io::Write;
        let mk = |name: &str, body: &[u8]| {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            z.start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
            z.write_all(body).unwrap();
            z.finish().unwrap().into_inner()
        };
        let (_a, p) = tmp("a.docx", &mk("../../evil.xml", b"x"));
        assert_eq!(go(&p).err().as_deref(), Some(UNKNOWN));
        // 25 MB of zeros squeezes to a few kB
        let (_b, p) = tmp("b.docx", &mk("word/document.xml", &vec![b' '; 25 << 20]));
        assert_eq!(go(&p).err().as_deref(), Some(TOO_BIG));
        let (_c, p) = tmp(
            "c.docx",
            &mk("word/document.xml", b"<w:document><w:p></w:document>"),
        );
        assert!(go(&p).is_err());
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }
    #[cfg(unix)]
    fn sh(
        c: &str,
        stop: &AtomicBool,
        deadline: Instant,
        cap: usize,
        mem: u64,
    ) -> Result<Vec<u8>, String> {
        run(cmd("sh", &["-c", c]), None, stop, deadline, cap, mem)
    }
    fn cmd(bin: &str, args: &[&str]) -> Command {
        let mut c = Command::new(bin);
        c.args(args);
        c
    }
    fn small(f: impl FnOnce(&mut Limits)) -> Limits {
        let mut l = Limits::default();
        f(&mut l);
        l
    }
    fn rd(p: &Path, l: &Limits) -> Result<Doc, String> {
        read_using(
            p,
            &AtomicBool::new(false),
            &mut |_, _| {},
            l,
            MODE.with(|c| c.get()),
        )
    }

    #[test]
    fn a_tool_that_will_not_start_is_not_read() {
        let e = run(
            cmd("wilco-no-such-tool", &[]),
            None,
            &AtomicBool::new(false),
            far(),
            10,
            1 << 30,
        )
        .err();
        assert_eq!(e.as_deref(), Some(CANT_READ));
    }

    #[cfg(unix)]
    #[test]
    fn a_chatty_tool_is_killed() {
        let r = sh("yes", &AtomicBool::new(false), far(), 1000, 3 << 30);
        assert_eq!(r.err().as_deref(), Some(TOO_MUCH));
    }

    #[cfg(unix)]
    #[test]
    fn stop_from_another_thread_ends_a_running_tool() {
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            s2.store(true, Ordering::SeqCst);
        });
        let t = Instant::now();
        let r = run(cmd("sleep", &["30"]), None, &stop, far(), 10, 3 << 30);
        assert_eq!(r.err().as_deref(), Some(STOPPED));
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn a_tool_past_the_deadline_is_killed() {
        let t = Instant::now();
        let d = t + Duration::from_secs(1);
        let r = run(
            cmd("sleep", &["30"]),
            None,
            &AtomicBool::new(false),
            d,
            10,
            3 << 30,
        );
        assert_eq!(r.err().as_deref(), Some(TOO_LONG));
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn one_deadline_covers_the_whole_read() {
        both(|| {
            let l = small(|l| l.time = Duration::ZERO);
            assert_eq!(
                rd(&fx("three-pages.pdf"), &l).err().as_deref(),
                Some(TOO_LONG)
            );
        });
    }

    #[test]
    fn one_deadline_covers_every_call() {
        let (_k, p) = tmp("big.pdf", &pdf(45));
        let l = small(|l| l.time = Duration::from_millis(1500));
        let r = read_with(
            &p,
            &AtomicBool::new(false),
            &mut |_, _| std::thread::sleep(Duration::from_millis(1600)),
            &l,
        );
        assert_eq!(r.err().as_deref(), Some(TOO_LONG));
    }

    #[test]
    fn the_memory_cap_is_set_only_where_the_os_takes_it() {
        assert_eq!(MEM_CAPPED, cfg!(any(target_os = "linux", windows)));
        // a helper with a cap still starts: on a Mac the cap must not reach the spawn
        #[cfg(unix)]
        assert!(sh("true", &AtomicBool::new(false), far(), 100, 1 << 30).is_ok());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn the_memory_limit_reaches_the_tool() {
        let r = sh("ulimit -v", &AtomicBool::new(false), far(), 100, 1 << 30).unwrap();
        assert_eq!(String::from_utf8_lossy(&r).trim(), "1048576");
    }

    #[test]
    fn the_text_budget_is_for_the_whole_pdf() {
        both(|| {
            // each batch of 20 pages is under the budget, both together are not
            let (_k, p) = tmp("big.pdf", &pdf(40));
            let one = go(&p).unwrap().pages[..20].join("").len();
            let l = small(|l| l.text = one + one / 2);
            assert_eq!(rd(&p, &l).err().as_deref(), Some(TOO_MUCH));
            assert_eq!(
                rd(&fx("three-pages.pdf"), &small(|l| l.text = 100))
                    .err()
                    .as_deref(),
                Some(TOO_MUCH)
            );
        });
    }

    #[test]
    fn a_bounded_read_stops_at_the_limit() {
        struct Count<R>(R, std::rc::Rc<std::cell::Cell<usize>>);
        impl<R: Read> Read for Count<R> {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.read(b)?;
                self.1.set(self.1.get() + n);
                Ok(n)
            }
        }
        let seen = std::rc::Rc::new(std::cell::Cell::new(0));
        let endless = Count(std::io::repeat(b' ').take(50_000_000), seen.clone());
        assert_eq!(bounded(endless, 1000).err().as_deref(), Some(TOO_BIG));
        assert_eq!(seen.get(), 1001);
    }

    #[test]
    fn a_docx_bigger_than_its_cap_is_too_big() {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        z.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
        z.write_all(&vec![b' '; 1 << 20]).unwrap();
        let (_k, p) = tmp("b.docx", &z.finish().unwrap().into_inner());
        let l = small(|l| l.file = 4096);
        assert_eq!(rd(&p, &l).err().as_deref(), Some(TOO_BIG));
    }

    #[cfg(unix)]
    #[test]
    fn not_ordinary_files_fail_plainly_and_fast() {
        let t = Instant::now();
        let d = tempfile::tempdir().unwrap();
        let fifo = d.path().join("pipe.txt");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert_eq!(go(&fifo).err().as_deref(), Some(NOT_A_FILE));
        assert_eq!(go(d.path()).err().as_deref(), Some(NOT_A_FILE));
        assert_eq!(
            go(Path::new("/dev/zero")).err().as_deref(),
            Some(NOT_A_FILE)
        );
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_name_starting_with_a_dash_reads() {
        both(|| {
            let (_k, p) = tmp("-v.pdf", &pdf(1));
            assert!(go(&p).unwrap().pages[0].contains("page 1 of Linia"));
        });
    }

    #[test]
    fn a_stray_form_feed_is_not_trusted_for_page_numbers() {
        assert_eq!(pages_of("a\x0cb\x0c", 2).unwrap(), vec!["a", "b"]);
        assert!(pages_of("a\x0cb\x0cc\x0c", 2).is_none());
        assert!(pages_of("a\x0cb", 2).is_none());
    }

    #[test]
    fn a_pdf_that_forbids_copying_is_refused() {
        both(|| {
            assert_eq!(go(&fx("nocopy.pdf")).err().as_deref(), Some(NO_COPY));
        });
    }

    #[test]
    fn nul_later_in_a_text_file_is_not_text() {
        let mut b = vec![b'a'; 9000];
        b.push(0);
        let (_k, p) = tmp("late.txt", &b);
        assert_eq!(go(&p).err().as_deref(), Some(UNKNOWN));
    }

    #[test]
    fn a_text_box_does_not_clear_its_paragraph() {
        let xml = br#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Before </w:t></w:r><w:r><w:txbxContent><w:p><w:r><w:t>boxed</w:t></w:r></w:p></w:txbxContent></w:r><w:r><w:t>after</w:t></w:r></w:p></w:body></w:document>"#;
        let t = docx_text(xml, 1 << 20).unwrap();
        assert!(t.contains("boxed"));
        assert!(t.contains("Before after"));
    }

    #[test]
    fn the_last_pages_line_wins() {
        let info = "Title: x\nPages: 99\nPages:   3\nEncrypted: no\n";
        assert_eq!(field(info, "Pages:"), Some("3"));
        assert_eq!(field(info, "Nope:"), None);
    }

    #[test]
    fn clean_name_drops_control_and_bidi() {
        assert_eq!(clean_name("a\u{202e}b\u{0}c\nd\u{2066}.txt"), "abcd.txt");
        let long = "x".repeat(200);
        let c = clean_name(&long);
        assert_eq!(c.chars().count(), 80);
        assert!(c.ends_with('…'));
        assert_eq!(clean_name("lease-2026.pdf"), "lease-2026.pdf");
    }
}
