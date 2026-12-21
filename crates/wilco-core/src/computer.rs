//! Use this computer, the tools: the grid, looking, listing windows, and every action with
//! its approval and refusals, over a screen driver (see `driver`). The private desk is the
//! Linux one (see `desk`).
use crate::docs::clean_name;
use crate::driver::{Driver, Field};
use crate::glyphs;
use crate::marks::{outline, png};
use crate::work::{Answer, Approval, Asked, Tool};
use image::{imageops, Rgba, RgbaImage};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod desk;
#[cfg(target_os = "linux")]
pub use desk::{desk_missing, focused_role, windows, Desk, NEEDS_BINS, NEEDS_CLIP, NEEDS_DESKTOP};

/// A mouse button the tools press.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Button {
    Left,
    Right,
}

pub const COLS: u32 = 16;
pub const ROWS: u32 = 9;
/// The time a screenshot may take.
pub const SHOT: Duration = Duration::from_secs(3);
/// The picture the model sees is at most this wide.
const WIDE: u32 = 1280;
/// A closer look is enlarged until its longer side is about this.
const CLOSE: u32 = 800;
const SCALE: u32 = 2;
const LABEL_PAD: u32 = 2;
const BOX: [u8; 4] = [20, 20, 20, 255];
const LINE: [u8; 4] = [255, 0, 255, 255];
const INK: [u8; 4] = [255, 255, 255, 255];
const FINE: [char; 4] = ['a', 'b', 'c', 'd'];

const STOPPED: &str = "Stopped";
const NO_CELL: &str = "Name a cell from A1 to P9, like F4.";

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: i64,
    pub app: String,
    pub title: String,
    pub focused: bool,
}

/// "F4" → (5, 3): column A–P and row 1–9, counted from 0. Case does not matter.
pub fn cell(name: &str) -> Option<(u32, u32)> {
    let mut ch = name.trim().chars();
    let (col, row) = (ch.next()?.to_ascii_uppercase(), ch.next()?);
    if ch.next().is_some() || !col.is_ascii_uppercase() {
        return None;
    }
    let c = col as u32 - 'A' as u32;
    let r = row.to_digit(10)?.checked_sub(1)?;
    (c < COLS && r < ROWS).then_some((c, r))
}

/// A cell's name again: (5, 3) → "F4".
fn cell_name((c, r): (u32, u32)) -> String {
    format!("{}{}", char::from(b'A' + c as u8), r + 1)
}

/// The middle of a cell on a desk of `size`.
pub fn centre((c, r): (u32, u32), (w, h): (u32, u32)) -> (u32, u32) {
    ((2 * c + 1) * w / (2 * COLS), (2 * r + 1) * h / (2 * ROWS))
}

/// (x, y, width, height) of the 3×3 cells around `cell`, moved inward at the edges.
fn block((c, r): (u32, u32), (w, h): (u32, u32)) -> (u32, u32, u32, u32) {
    let (bc, br) = (c.clamp(1, COLS - 2) - 1, r.clamp(1, ROWS - 2) - 1);
    let (x0, y0) = (bc * w / COLS, br * h / ROWS);
    (x0, y0, (bc + 3) * w / COLS - x0, (br + 3) * h / ROWS - y0)
}

/// The middle of a finer cell ("a1" to "d4") of the block around `cell`.
pub fn fine_centre(cell: (u32, u32), fine: &str, size: (u32, u32)) -> Option<(u32, u32)> {
    let (i, j) = fine_cell(fine)?;
    let (x0, y0, w, h) = block(cell, size);
    Some((x0 + (2 * i + 1) * w / 8, y0 + (2 * j + 1) * h / 8))
}

/// Draws `cols` × `rows` cells: 1 px lines and each cell's name on a dark box.
fn draw_grid(img: &mut RgbaImage, cols: u32, rows: u32, name: impl Fn(u32, u32) -> String) {
    let (w, h) = img.dimensions();
    for c in 1..cols {
        for y in 0..h {
            img.put_pixel(c * w / cols, y, Rgba(LINE));
        }
    }
    for r in 1..rows {
        for x in 0..w {
            img.put_pixel(x, r * h / rows, Rgba(LINE));
        }
    }
    for c in 0..cols {
        for r in 0..rows {
            let text = name(c, r);
            let n = text.chars().count() as u32;
            let (x0, y0) = (c * w / cols + 1, r * h / rows + 1);
            let bw = n * (glyphs::WIDTH + 1) * SCALE - SCALE + 2 * LABEL_PAD;
            let bh = glyphs::HEIGHT * SCALE + 2 * LABEL_PAD;
            for x in x0..(x0 + bw).min(w) {
                for y in y0..(y0 + bh).min(h) {
                    img.put_pixel(x, y, Rgba(BOX));
                }
            }
            for (k, ch) in text.chars().enumerate() {
                let Some(g) = glyphs::glyph(ch) else { continue };
                let gx = x0 + LABEL_PAD + k as u32 * (glyphs::WIDTH + 1) * SCALE;
                for (gy, bits) in g.iter().enumerate() {
                    for bit in 0..glyphs::WIDTH {
                        if bits >> (glyphs::WIDTH - 1 - bit) & 1 == 1 {
                            for (dx, dy) in (0..SCALE).flat_map(|a| (0..SCALE).map(move |b| (a, b)))
                            {
                                let (x, y) = (
                                    gx + bit * SCALE + dx,
                                    y0 + LABEL_PAD + gy as u32 * SCALE + dy,
                                );
                                if x < w && y < h {
                                    img.put_pixel(x, y, Rgba(INK));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The whole screen as the model sees it: at most 1280 wide, cells A1 to P9.
fn grid_png(img: RgbaImage) -> Vec<u8> {
    png(&grid_img(img))
}

/// The last look as the model saw it, with the place it plans to act on outlined in red,
/// for the panel's tray: in memory only.
/// Drawn outside the lock: a look or an approval never waits for it.
pub fn seen(desk: &dyn Driver) -> Option<Vec<u8>> {
    let s = desk.last().lock().unwrap().clone()?;
    Some(seen_png(&s))
}

fn seen_png(s: &Seen) -> Vec<u8> {
    let mut img = grid_img(s.img.clone());
    let size = img.dimensions();
    if let Some((_, r)) = s.planned.as_deref().and_then(|t| spot(s, t, size)) {
        outline(&mut img, r);
    }
    png(&img)
}

fn grid_img(img: RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut img = if w > WIDE {
        imageops::resize(
            &img,
            WIDE,
            (h * WIDE / w).max(1),
            imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    draw_grid(&mut img, COLS, ROWS, |c, r| cell_name((c, r)));
    img
}

/// A block of 3×3 cells, enlarged, with the finer cells a1 to d4.
fn fine_png(img: RgbaImage) -> Vec<u8> {
    let (w, h) = img.dimensions();
    let k = CLOSE as f64 / w.max(h).max(1) as f64;
    let mut img = if k > 1.0 {
        let (nw, nh) = ((w as f64 * k) as u32, (h as f64 * k) as u32);
        imageops::resize(&img, nw, nh, imageops::FilterType::Triangle)
    } else {
        img
    };
    draw_grid(&mut img, 4, 4, |c, r| {
        format!("{}{}", FINE[c as usize], r + 1)
    });
    png(&img)
}

/// A picture of the whole desk with the grid on it, and the one line it
/// becomes later ("looked at the screen: Firefox, Downloads"). The window in front's
/// controls are numbered for the next click (see `numbered`).
pub fn look(desk: &dyn Driver, stop: &AtomicBool) -> Result<(Vec<u8>, String), String> {
    let img = desk.shot(None, stop)?;
    let size = desk.size(stop)?;
    let tree = desk.sway_json("get_tree", stop)?;
    let node = nodes(&tree).find(|n| n["focused"] == true && n["pid"].is_i64());
    let focused = node.map(window_of);
    let rect = node.map(rect);
    let elements = match node.and_then(|n| Some((n["pid"].as_i64()?, content(n)))) {
        Some((pid, window)) => desk.controls(pid, window),
        None => vec![],
    };
    checked(stop)?;
    let summary = match &focused {
        Some(w) => format!("looked at the screen: {}", named(w)),
        None => "looked at the screen".into(),
    };
    *desk.last().lock().unwrap() = Some(Seen {
        img: img.clone(),
        focused,
        size,
        rect,
        planned: None,
        elements,
    });
    Ok((grid_png(img), summary))
}

/// The cells around `cell`, enlarged, with the finer grid.
/// The block is in the desk's logical units, as `grim -g` and the virtual pointer take
/// them, so a scaled screen still lines up; the picture's own pixels are only cut in
/// proportion. shortcut: one screen at 0,0, as the nested sway has; add the output's
/// offset if a desk ever has more.
pub fn look_closer(desk: &dyn Driver, cell_: &str, stop: &AtomicBool) -> Result<Vec<u8>, String> {
    let c = cell(cell_).ok_or(NO_CELL)?;
    let (x, y, w, h) = block(c, desk.size(stop)?);
    Ok(fine_png(desk.shot(Some((x, y, w, h)), stop)?))
}

fn parse_windows(tree: &Value) -> Vec<Window> {
    nodes(tree)
        .filter(|n| n["pid"].is_i64() && matches!(n["type"].as_str(), Some("con" | "floating_con")))
        .map(window_of)
        .collect()
}

/// Every node of a sway tree, in the tree's order.
fn nodes(tree: &Value) -> impl Iterator<Item = &Value> {
    let mut todo = vec![tree];
    std::iter::from_fn(move || {
        let n = todo.pop()?;
        // children pushed last-first, so the walk keeps the tree's order
        let kids = ["floating_nodes", "nodes"].map(|k| n[k].as_array().into_iter().flatten());
        let [floating, tiled] = kids;
        let mut kids: Vec<&Value> = tiled.chain(floating).collect();
        kids.reverse();
        todo.extend(kids);
        Some(n)
    })
}

fn window_of(n: &Value) -> Window {
    let app = n["app_id"]
        .as_str()
        .or(n["window_properties"]["class"].as_str());
    Window {
        id: n["id"].as_i64().unwrap_or(0),
        app: clean_name(app.unwrap_or("")),
        title: clean_name(n["name"].as_str().unwrap_or("")),
        focused: n["focused"] == true,
    }
}

/// "app, title", or the title alone when the window names no app.
fn named(w: &Window) -> String {
    if w.app.is_empty() {
        w.title.clone()
    } else {
        format!("{}, {}", w.app, w.title)
    }
}

fn listed(ws: &[Window]) -> String {
    if ws.is_empty() {
        return "No windows are open.".into();
    }
    let line = |w: &Window| {
        let f = if w.focused { " (has the focus)" } else { "" };
        format!("[{}] {}{f}", w.id, named(w))
    };
    ws.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// `look()`: the whole desk with the grid. Never asks.
pub struct Look(pub Arc<dyn Driver>);
/// `look_closer(cell)`: the cells around one cell, finer. Never asks.
pub struct LookCloser(pub Arc<dyn Driver>);
/// `windows()`: the open windows, apps and titles. Never asks.
pub struct Windows(pub Arc<dyn Driver>);

fn no_args() -> Value {
    json!({"type": "object", "properties": {}})
}

impl Tool for Look {
    fn name(&self) -> &'static str {
        "look"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Takes a picture of the screen with a grid on it: columns A to P, rows 1 to 9. Name a place by its cell, like F4.",
            "parameters": no_args(),
        }})
    }
    fn icon(&self) -> &'static str {
        "eye"
    }
    fn says(&self, _: &Value) -> (String, String) {
        let at = if self.0.real() {
            "your screen"
        } else {
            "the private desk"
        };
        (format!("Looking at {at}"), "Looked at the screen".into())
    }
    fn asks(&self, _: &Value, _: &Asked) -> Option<Approval> {
        None
    }
    fn limit(&self) -> Duration {
        SHOT
    }
    fn acts(&self) -> bool {
        false
    }
    fn run(&self, _: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let _aside = self.0.aside()?;
        let (picture, short) = look(self.0.as_ref(), stop)?;
        let front = short
            .strip_prefix("looked at the screen: ")
            .map_or("No window has the focus.".into(), |f| {
                format!("In front: {f}.")
            });
        let listed = match self.0.last().lock().unwrap().as_ref() {
            Some(s) => listed_elements(&s.elements, s.size),
            None => String::new(),
        };
        let text = format!("The screen with a grid: columns A to P, rows 1 to 9. {front} For a small target, look_closer at its cell. {listed}");
        Ok(Answer {
            text: text.trim_end().to_string(),
            short,
            picture: Some(picture),
        })
    }
}

fn cell_arg(args: &Value) -> Option<(u32, u32)> {
    cell(args["cell"].as_str().unwrap_or(""))
}

impl Tool for LookCloser {
    fn name(&self) -> &'static str {
        "look_closer"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Shows one cell of the screen's grid and the cells around it, larger, split into a finer grid: columns a to d, rows 1 to 4.",
            "parameters": {"type": "object", "properties": {
                "cell": {"type": "string", "description": "A cell from the last look, like F4."},
            }, "required": ["cell"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "eye"
    }
    fn says(&self, args: &Value) -> (String, String) {
        let c = cell_arg(args).map_or("?".into(), cell_name);
        (
            format!("Looking closer at {c}"),
            format!("Looked closer at {c}"),
        )
    }
    fn asks(&self, _: &Value, _: &Asked) -> Option<Approval> {
        None
    }
    fn limit(&self) -> Duration {
        SHOT
    }
    fn acts(&self) -> bool {
        false
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let c = cell_name(cell_arg(args).ok_or(NO_CELL)?);
        let _aside = self.0.aside()?;
        let picture = look_closer(self.0.as_ref(), &c, stop)?;
        Ok(Answer {
            text: format!("{c} and the cells around it, split into a finer grid: columns a to d, rows 1 to 4. Name a place by both, like {c} b2."),
            short: format!("looked closer at {c}"),
            picture: Some(picture),
        })
    }
}

impl Tool for Windows {
    fn name(&self) -> &'static str {
        "windows"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Lists the open windows: app, title, and which one has the focus.",
            "parameters": no_args(),
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, _: &Value) -> (String, String) {
        ("Listing the windows".into(), "Listed the windows".into())
    }
    fn asks(&self, _: &Value, _: &Asked) -> Option<Approval> {
        None
    }
    fn limit(&self) -> Duration {
        SHOT
    }
    fn acts(&self) -> bool {
        false
    }
    fn run(&self, _: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let ws = self.0.windows(stop)?;
        Ok(Answer {
            text: listed(&ws),
            short: format!("listed {} windows", ws.len()),
            picture: None,
        })
    }
}

/// The time one action may take.
pub const ACTION: Duration = Duration::from_secs(5);
/// The most one `type` step types: each character is checked as it goes.
pub const MOST_TYPED: usize = 100;
const NO_PLACE: &str =
    "Name a place like F4, F4 b2 after a closer look, or a control's number like 7.";
const LOOK_FIRST: &str = "Look at the screen first, then name a place on it.";
const LOOK_AGAIN: &str = "The screen changed since the last look. Look again.";
const NO_FRONT: &str = "No window is in front. List the windows, then focus one.";
const NO_PASTE: &str =
    "Wilco does not paste where it cannot tell whether the field is a password field.";

/// The person's approval switch, shared with the rest of Wilco.
pub type Switch = Arc<Mutex<crate::config::Approvals>>;

/// The tools for a job on `desk`: looking, then acting, each action with the person's yes
/// (on the private desk, Approve all lets them run without it).
pub fn tools(desk: Arc<dyn Driver>, sw: Switch) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(Look(desk.clone())),
        Box::new(LookCloser(desk.clone())),
        Box::new(Windows(desk.clone())),
        Box::new(Focus(desk.clone(), sw.clone())),
        Box::new(Click(desk.clone(), sw.clone())),
        Box::new(Type {
            desk: desk.clone(),
            sw: sw.clone(),
            pinned: Mutex::new(None),
        }),
        Box::new(Keys {
            desk: desk.clone(),
            sw: sw.clone(),
            pinned: Mutex::new(None),
        }),
        Box::new(Scroll(desk, sw)),
    ]
}

/// Approve all lets an action on the private desk run without its card, once the card could be
/// made (so every check `asks` makes still holds); on Your screen every action asks.
/// `card` is the tool's `asks`, called only when the switch could spare it: asking again
/// re-pins the window, so under "Ask for risky" the card shown must be the only call.
fn approved_by_switch(real: bool, sw: &Switch, card: impl FnOnce() -> Option<Approval>) -> bool {
    !real && *sw.lock().unwrap() == crate::config::Approvals::All && card().is_some()
}

/// The window in front now, with its app's process and where its content is; asked within `SHOT`.
fn front(desk: &dyn Driver) -> Option<(Window, i64, [i64; 4])> {
    let tree = desk
        .sway_json_until("get_tree", &AtomicBool::new(false), Instant::now() + SHOT)
        .ok()?;
    let n = nodes(&tree).find(|n| n["focused"] == true && n["pid"].is_i64())?;
    Some((window_of(n), n["pid"].as_i64()?, content(n)))
}

/// Where window `id` is now.
fn rect_now(desk: &dyn Driver, id: i64, stop: &AtomicBool) -> Result<Option<[i64; 4]>, String> {
    let tree = desk.sway_json("get_tree", stop)?;
    let r = nodes(&tree).find(|n| n["id"] == id).map(rect);
    Ok(r)
}

fn rect(n: &Value) -> [i64; 4] {
    ["x", "y", "width", "height"].map(|k| n["rect"][k].as_i64().unwrap_or(0))
}

/// Where a window's content is on the desk: inside its border and title bar.
fn content(n: &Value) -> [i64; 4] {
    if !n["window_rect"].is_object() {
        return rect(n);
    }
    let [x, y, ..] = rect(n);
    let [wx, wy, w, h] =
        ["x", "y", "width", "height"].map(|k| n["window_rect"][k].as_i64().unwrap_or(0));
    [x + wx, y + wy, w, h]
}

/// What the password guard says about the window in front and its focused field now.
/// The guard's word: refused, or a note for the approval (none when it is a plain field).
type Verdict = Result<Option<String>, String>;

fn verdict_now(desk: &dyn Driver) -> Option<(Window, Verdict, Option<Field>)> {
    let (w, pid, _) = front(desk)?;
    let field = desk.field(pid);
    let role = field.as_ref().map(|f| f.role.as_str());
    let verdict = typing_refused(role, &w.title, &w.app);
    Some((w, verdict, field))
}

/// [`verdict_now`] for a card: on Your screen the panel steps aside while the guard reads,
/// since the panel holds the keyboard and the window in front would show no focused field.
fn verdict_asked(desk: &dyn Driver) -> Option<(Window, Verdict, Option<Field>)> {
    let _aside = desk.aside().ok()?;
    verdict_now(desk)
}

/// A window as an approval names it: its title (else its app), with nothing hidden in it.
fn title_or_desk(w: Option<&Window>) -> String {
    w.map_or("the desk".into(), |w| {
        clean_name(if w.title.is_empty() { &w.app } else { &w.title })
    })
}

fn checked(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::SeqCst) {
        return Err(STOPPED.into());
    }
    Ok(())
}

/// The window the person approved, in front again (focused when another came forward).
fn pinned_front(
    desk: &dyn Driver,
    pinned: Option<i64>,
    stop: &AtomicBool,
) -> Result<Window, String> {
    checked(stop)?;
    let id = pinned.ok_or("This step was not shown to you first, so it did not run.")?;
    match front(desk) {
        Some((w, _, _)) if w.id == id => Ok(w),
        _ => desk.focus(id, stop),
    }
}

/// The window of the last look, focused again, and the place on the screen as it is now.
/// Refused when the screen or that window changed since the look: the place would be wrong.
/// A control's number is aimed only when that control is still where the look saw it.
fn aim_now(
    desk: &dyn Driver,
    target: &str,
    stop: &AtomicBool,
) -> Result<(u32, u32, (u32, u32)), String> {
    let (seen_front, size, was, elements) = {
        let last = desk.last().lock().unwrap();
        let seen = last.as_ref().ok_or(LOOK_FIRST)?;
        (
            seen.focused.clone(),
            seen.size,
            seen.rect,
            seen.elements.clone(),
        )
    };
    checked(stop)?;
    if let Some(w) = &seen_front {
        desk.focus(w.id, stop)?;
        if rect_now(desk, w.id, stop)? != was {
            return Err(LOOK_AGAIN.into());
        }
    }
    let now = desk.size(stop)?;
    if now != size {
        return Err(LOOK_AGAIN.into());
    }
    let (x, y) = aim(target, now, &elements)?;
    if let Some(n) = number(target) {
        let e = elements
            .iter()
            .find(|e| e.n == n)
            .ok_or_else(|| no_control(n))?;
        let moved = || format!("Control {n} moved or is gone since the last look. Look again.");
        let (w, pid, rect) = front(desk).ok_or_else(moved)?;
        let same = seen_front.as_ref().is_some_and(|f| f.id == w.id);
        if !same || !still_there(e, &desk.controls(pid, rect)) {
            return Err(moved());
        }
    }
    checked(stop)?;
    Ok((x, y, now))
}

/// An approval at `target` on the last look, or none when there is no place to ask about.
fn ask_at(desk: &dyn Driver, target: &str, what: impl FnOnce(&str) -> String) -> Option<Approval> {
    pointable(target).then_some(())?;
    let mut last = desk.last().lock().unwrap();
    let seen = last.as_mut()?;
    if let Some(n) = number(target) {
        seen.elements.iter().find(|e| e.n == n)?;
    }
    seen.planned = Some(target.into());
    let what = what(&title_or_desk(seen.focused.as_ref()));
    Some(act_approval(what, Some(seen), target))
}

/// Why a click or scroll at `target` cannot be asked about.
fn why_not_at(desk: &dyn Driver, target: &str) -> String {
    let last = desk.last().lock().unwrap();
    let known = |n| {
        last.as_ref()
            .is_some_and(|s| s.elements.iter().any(|e| e.n == n))
    };
    if !pointable(target) {
        NO_PLACE.into()
    } else if last.is_none() {
        LOOK_FIRST.into()
    } else if let Some(n) = number(target).filter(|&n| !known(n)) {
        no_control(n)
    } else {
        "This step could not be shown to you first, so it did not run.".into()
    }
}

fn target_of(args: &Value) -> String {
    args["cell"].as_str().unwrap_or("").trim().to_string()
}

/// A target as steps and approvals name it: "F4", or "control 7" for a number.
fn shown(target: &str) -> String {
    match number(target) {
        Some(_) => format!("control {target}"),
        None => target.into(),
    }
}

fn text_arg(args: &Value, key: &str) -> String {
    args[key].as_str().unwrap_or("").to_string()
}

/// `focus(window)`: brings a window to the front. Asks.
pub struct Focus(pub Arc<dyn Driver>, pub Switch);
/// `click(cell, button)`: one click at a place of the last look. Asks, with the place shown.
pub struct Click(pub Arc<dyn Driver>, pub Switch);
/// `type(text)`: types into the window in front. Asks, with the text; never into a password field.
pub struct Type {
    desk: Arc<dyn Driver>,
    sw: Switch,
    /// The window the person said yes to typing in.
    pinned: Mutex<Option<i64>>,
}
/// `keys(combo)`: presses a key, with modifiers. Asks; never in a password field.
pub struct Keys {
    desk: Arc<dyn Driver>,
    sw: Switch,
    /// The window the person said yes to pressing keys in.
    pinned: Mutex<Option<i64>>,
}
/// `scroll(cell, direction)`: scrolls at a place of the last look. Asks, with the place shown.
pub struct Scroll(pub Arc<dyn Driver>, pub Switch);

const NO_MIDDLE: &str = "Wilco does not middle-click: it pastes into the field under the pointer.";

/// [`button_of`], where on Your screen there is no right-click: its menu's Paste would paste
/// whatever the person copied, a password too.
fn button_on(real: bool, args: &Value) -> Result<Button, String> {
    match button_of(args)? {
        Button::Right if real => Err(
            "On your screen Wilco does not right-click: its menu could paste what you copied."
                .into(),
        ),
        b => Ok(b),
    }
}

/// Keys that reach past the window on Your screen: Super runs the desktop's own shortcuts (apps,
/// menus, commands), Ctrl+Alt+F-keys and Ctrl+Alt+Delete reach the system, and a paste (or
/// Shift+F10's context menu) would paste the person's own clipboard. The Menu key is no key
/// [`keys`] knows.
fn real_keys_refused(k: &Combo) -> Result<(), String> {
    keys_refused_on(k, crate::platform::Target::HERE.os)
}

/// [`real_keys_refused`] on `os`'s desktop.
fn keys_refused_on(k: &Combo, os: crate::platform::Os) -> Result<(), String> {
    use crate::platform::Os;
    let (mac, windows) = (os == Os::Macos, os == Os::Windows);
    let has = |m: &str| k.mods.contains(&m);
    let fkey = k
        .key
        .strip_prefix('F')
        .is_some_and(|n| n.parse::<u8>().is_ok());
    if mac && has("logo") {
        return Err(
            "On your screen Wilco does not press Cmd: it runs your Mac's own shortcuts.".into(),
        );
    }
    // Control with a function key reaches the menu bar, the Dock and the status menus
    if mac && has("ctrl") && fkey {
        return Err("On your screen Wilco does not press keys that reach the system.".into());
    }
    if windows && has("logo") {
        return Err(
            "On your screen Wilco does not press the Windows key: it runs Windows' own shortcuts."
                .into(),
        );
    }
    if has("logo") {
        return Err(
            "On your screen Wilco does not press Super: it runs your desktop's own shortcuts."
                .into(),
        );
    }
    // Alt+F4 closes the app in front, Alt+Tab and Alt+Esc leave it, Alt+Space opens its
    // window menu, Ctrl+Esc opens Start and Ctrl+Shift+Esc the Task Manager
    if windows
        && ((has("alt") && matches!(k.key.as_str(), "F4" | "Tab" | "Escape" | "space"))
            || (has("ctrl") && k.key == "Escape"))
    {
        return Err("On your screen Wilco does not press keys that reach the system.".into());
    }
    if has("ctrl") && has("alt") && (fkey || k.key == "Delete") {
        return Err("On your screen Wilco does not press keys that reach the system.".into());
    }
    // shift+F10 opens a context menu, whose Paste is a key away
    if pastes(k) || (k.key == "F10" && has("shift")) {
        return Err("On your screen Wilco does not paste: the clipboard is yours.".into());
    }
    Ok(())
}

/// The window in front must be the one the person approved.
fn still_front(approved: i64, front: Option<&Window>) -> Result<(), String> {
    match front {
        Some(w) if w.id == approved => Ok(()),
        _ => Err(MOVED.into()),
    }
}

/// Whether typing asks for the window in front before character `i`: on Your screen before
/// every one (no field may show where the keys go), on the desk every 8.
fn checks_front(real: bool, i: usize) -> bool {
    real || (i.is_multiple_of(8) && i > 0)
}

fn button_of(args: &Value) -> Result<Button, String> {
    match args["button"].as_str().unwrap_or("left") {
        "left" => Ok(Button::Left),
        "right" => Ok(Button::Right),
        "middle" => Err(NO_MIDDLE.into()),
        _ => Err("The button is left or right.".into()),
    }
}

fn place_param() -> Value {
    json!({"type": "string", "description": "A cell of the last look, like F4, a finer cell after look_closer, like F4 b2, or a control's number from the last look, like 7."})
}

/// Plain text only: keys like Return and Tab go through `keys`, where the guard sees them.
pub fn text_refused(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err("There is nothing to type.".into());
    }
    if text.chars().any(char::is_control) {
        return Err("Type plain text only. Press Return, Tab and other keys with keys.".into());
    }
    // what the card would not show: direction marks, zero-width and other format characters
    if text.chars().any(crate::docs::invisible) {
        return Err("Type plain text only, without hidden characters.".into());
    }
    if text.chars().count() > MOST_TYPED {
        return Err(format!(
            "Type at most {MOST_TYPED} characters at a time, then the rest in another step."
        ));
    }
    Ok(())
}

/// A combination that pastes: what it pastes could be anything, a password too.
fn pastes(k: &Combo) -> bool {
    (k.key == "v" && k.mods.contains(&"ctrl")) || (k.key == "Insert" && k.mods.contains(&"shift"))
}

/// Whether `keys` may press `k` where the guard said `verdict`: nothing in a password
/// field, and no paste where it cannot tell.
fn keys_allowed(k: &Combo, verdict: &Result<Option<String>, String>) -> Result<(), String> {
    match verdict {
        Err(e) => Err(e.clone()),
        Ok(Some(_)) if pastes(k) => Err(NO_PASTE.into()),
        _ => Ok(()),
    }
}

impl Tool for Focus {
    fn name(&self) -> &'static str {
        "focus"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Brings a window to the front, by its number from windows().",
            "parameters": {"type": "object", "properties": {
                "window": {"type": "integer", "description": "The window's number, like 5."},
            }, "required": ["window"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, _: &Value) -> (String, String) {
        ("Switching windows".into(), "Switched windows".into())
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        let id = args["window"].as_i64()?;
        let tree = self
            .0
            .sway_json_until("get_tree", &AtomicBool::new(false), Instant::now() + SHOT)
            .ok()?;
        let w = parse_windows(&tree).into_iter().find(|w| w.id == id)?;
        Some(Approval {
            what: format!("Switch to {}", title_or_desk(Some(&w))),
            typed: None,
            note: None,
            picture: None,
            rule: None,
            group: None,
            covers: None,
            yes: None,
        })
    }
    fn why_not(&self, args: &Value) -> String {
        match args["window"].as_i64() {
            None => "Name a window by its number from windows().".into(),
            Some(_) => "That window is not open. List the windows again.".into(),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.0.real()
    }
    fn runs_unasked(&self, args: &Value, ctx: &Asked) -> bool {
        approved_by_switch(self.0.real(), &self.1, || self.asks(args, ctx))
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let id = args["window"]
            .as_i64()
            .ok_or("Name a window by its number from windows().")?;
        checked(stop)?;
        let _aside = self.0.aside()?;
        let w = self.0.focus(id, stop)?;
        let t = title_or_desk(Some(&w));
        Ok(Answer {
            text: format!("Switched to {t}. Look again to see it."),
            short: format!("switched to {t}"),
            picture: None,
        })
    }
}

impl Tool for Click {
    fn name(&self) -> &'static str {
        "click"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Clicks once at a place on the screen of the last look.",
            "parameters": {"type": "object", "properties": {
                "cell": place_param(),
                "button": {"type": "string", "enum": ["left", "right"], "description": "Left unless said otherwise."},
            }, "required": ["cell"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, args: &Value) -> (String, String) {
        let t = shown(&target_of(args));
        (format!("Clicking {t}"), format!("Clicked {t}"))
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        let how = match button_on(self.0.real(), args).ok()? {
            Button::Left => "Click",
            Button::Right => "Right-click",
        };
        let t = target_of(args);
        let said = shown(&t);
        ask_at(self.0.as_ref(), &t, |front| {
            format!("{how} {said} in {front}")
        })
    }
    fn said_no(&self) {
        self.0.unplan();
    }
    fn why_not(&self, args: &Value) -> String {
        match button_on(self.0.real(), args) {
            Err(e) => e,
            Ok(_) => why_not_at(self.0.as_ref(), &target_of(args)),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.0.real()
    }
    fn runs_unasked(&self, args: &Value, ctx: &Asked) -> bool {
        approved_by_switch(self.0.real(), &self.1, || self.asks(args, ctx))
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let button = button_on(self.0.real(), args)?;
        let t = target_of(args);
        if !pointable(&t) {
            return Err(NO_PLACE.into());
        }
        let _aside = self.0.aside()?;
        let (x, y, size) = aim_now(self.0.as_ref(), &t, stop)?;
        // a menu's Paste would bypass every check: nothing is left to paste on the desk. On
        // Your screen the clipboard is the person's own, and every action there is asked
        if !self.0.real() {
            self.0.clear_clipboard("click", stop)?;
        }
        self.0.click((x, y), size, button, stop)?;
        Ok(Answer {
            text: format!("Clicked {}. Look again to see what changed.", shown(&t)),
            short: format!("clicked {}", shown(&t)),
            picture: None,
        })
    }
}

impl Tool for Type {
    fn name(&self) -> &'static str {
        "type"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": format!("Types plain text (at most {MOST_TYPED} characters) into the window in front, where its cursor is. Never into password fields. Press Return or Tab with keys."),
            "parameters": {"type": "object", "properties": {
                "text": {"type": "string", "description": "The text to type."},
            }, "required": ["text"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, _: &Value) -> (String, String) {
        ("Typing".into(), "Typed".into())
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        *self.pinned.lock().unwrap() = None;
        self.desk.unplan();
        let text = text_arg(args, "text");
        text_refused(&text).ok()?;
        let (front, verdict, _) = verdict_asked(self.desk.as_ref())?;
        let note = verdict.ok()?;
        *self.pinned.lock().unwrap() = Some(front.id);
        Some(Approval {
            what: format!("Type in {}", title_or_desk(Some(&front))),
            typed: Some(text),
            note,
            picture: None,
            rule: None,
            group: None,
            covers: None,
            yes: None,
        })
    }
    fn why_not(&self, args: &Value) -> String {
        if let Err(e) = text_refused(&text_arg(args, "text")) {
            return e;
        }
        match verdict_asked(self.desk.as_ref()) {
            None => NO_FRONT.into(),
            Some((_, Err(e), _)) => e,
            Some(_) => "This step could not be shown to you first, so it did not run.".into(),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.desk.real()
    }
    fn runs_unasked(&self, args: &Value, ctx: &Asked) -> bool {
        approved_by_switch(self.desk.real(), &self.sw, || self.asks(args, ctx))
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let text = text_arg(args, "text");
        text_refused(&text)?;
        let pinned = self.pinned.lock().unwrap().take();
        let _aside = self.desk.aside()?;
        let w = pinned_front(self.desk.as_ref(), pinned, stop)?;
        // the field may have changed while the person read the approval
        let (front, verdict, field) = verdict_now(self.desk.as_ref()).ok_or(NO_FRONT)?;
        verdict?;
        if front.id != w.id {
            return Err(MOVED.into());
        }
        let total = text.chars().count();
        let moved = |i| {
            format!("Stopped typing after {i} of {total} characters: the focus moved. Look again.")
        };
        // the field's text length and caret after the last character
        let mut was = None;
        self.desk.type_text(&text, &mut |i| {
            if i < total {
                checked(stop)?;
            }
            // the window: on Your screen before every character, on the desk every 8
            if checks_front(self.desk.real(), i) && front_id(self.desk.as_ref()) != Some(w.id) {
                return Err(moved(i));
            }
            let Some(field) = &field else { return Ok(()) };
            // keys and AT-SPI travel apart: the last character must show up in the field
            // before the next is sent, else it went somewhere else
            let end = Instant::now() + ARRIVES;
            loop {
                let (focused, now) = field.now().ok_or_else(|| moved(i))?;
                let now = now.ok_or(NO_TEXT)?;
                let arrived = i == 0 || was != Some(now);
                if arrived {
                    was = Some(now);
                }
                // the next character goes nowhere but the approved field
                if !focused && (i < total || !arrived) {
                    return Err(moved(i));
                }
                if arrived {
                    return Ok(());
                }
                if Instant::now() >= end {
                    return Err(format!(
                        "Stopped typing: character {i} of {total} did not show up in the field. Look again."
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        })?;
        let t = title_or_desk(Some(&w));
        Ok(Answer {
            text: format!("Typed it into {t}."),
            short: format!("typed into {t}"),
            picture: None,
        })
    }
}

const MOVED: &str = "The focus moved before typing began. Look again.";
const NO_TEXT: &str = "Wilco cannot see what arrives in this field, so it does not type there.";
/// How long a typed character has to show up in the field.
const ARRIVES: Duration = Duration::from_millis(300);

fn front_id(desk: &dyn Driver) -> Option<i64> {
    front(desk).map(|(w, _, _)| w.id)
}

/// A combination `keys` may press: a character key is text unless Ctrl, Alt or Super is
/// held, and text goes through `type`, past its checks.
fn pressable(combo: &str) -> Result<Combo, String> {
    let k = keys(combo)?;
    let command = k.mods.iter().any(|m| matches!(*m, "ctrl" | "alt" | "logo"));
    if k.key.chars().count() == 1 && !command {
        return Err("Type text with type, not keys.".into());
    }
    Ok(k)
}

impl Keys {
    /// The keys asked for, as `keys` may press them here.
    fn pressable(&self, args: &Value) -> Result<Combo, String> {
        let k = pressable(&text_arg(args, "keys"))?;
        if self.desk.real() {
            real_keys_refused(&k)?;
        }
        Ok(k)
    }
}

impl Tool for Keys {
    fn name(&self) -> &'static str {
        "keys"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Presses a key, with modifiers if any, in the window in front.",
            "parameters": {"type": "object", "properties": {
                "keys": {"type": "string", "description": "Like ctrl+l, Return, shift+Tab or f5."},
            }, "required": ["keys"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, args: &Value) -> (String, String) {
        let k = keys(&text_arg(args, "keys")).map_or("keys".into(), |k| k.said());
        (format!("Pressing {k}"), format!("Pressed {k}"))
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        *self.pinned.lock().unwrap() = None;
        self.desk.unplan();
        let k = self.pressable(args).ok()?;
        let (front, verdict, _) = verdict_asked(self.desk.as_ref())?;
        keys_allowed(&k, &verdict).ok()?;
        *self.pinned.lock().unwrap() = Some(front.id);
        Some(Approval {
            what: format!("Press {}", k.said()),
            typed: None,
            note: None,
            picture: None,
            rule: None,
            group: None,
            covers: None,
            yes: None,
        })
    }
    fn why_not(&self, args: &Value) -> String {
        let k = match self.pressable(args) {
            Ok(k) => k,
            Err(e) => return e,
        };
        match verdict_asked(self.desk.as_ref()) {
            None => NO_FRONT.into(),
            Some((_, v, _)) => keys_allowed(&k, &v).err().unwrap_or_else(|| {
                "This step could not be shown to you first, so it did not run.".into()
            }),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.desk.real()
    }
    fn runs_unasked(&self, args: &Value, ctx: &Asked) -> bool {
        approved_by_switch(self.desk.real(), &self.sw, || self.asks(args, ctx))
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let k = self.pressable(args)?;
        let pinned = self.pinned.lock().unwrap().take();
        let _aside = self.desk.aside()?;
        let w = pinned_front(self.desk.as_ref(), pinned, stop)?;
        // shift+F10 and arrows can reach a menu's Paste where AT-SPI cannot tell the field;
        // a paste key itself is guarded below and keeps what it pastes
        if !pastes(&k) && !self.desk.real() {
            self.desk.clear_clipboard("press the keys", stop)?;
        }
        checked(stop)?;
        // the last thing before the keys: the approved window is in front, and not a password
        let (front, verdict, _) = verdict_now(self.desk.as_ref()).ok_or(NO_FRONT)?;
        still_front(w.id, Some(&front))?;
        keys_allowed(&k, &verdict)?;
        self.desk.keys(&k, stop)?;
        Ok(Answer {
            text: format!("Pressed {}.", k.said()),
            short: format!("pressed {}", k.said()),
            picture: None,
        })
    }
}

fn down_of(args: &Value) -> Option<bool> {
    match args["direction"].as_str()? {
        "down" => Some(true),
        "up" => Some(false),
        _ => None,
    }
}

impl Tool for Scroll {
    fn name(&self) -> &'static str {
        "scroll"
    }
    fn spec(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name(),
            "description": "Scrolls up or down at a place on the screen of the last look.",
            "parameters": {"type": "object", "properties": {
                "cell": place_param(),
                "direction": {"type": "string", "enum": ["up", "down"]},
            }, "required": ["cell", "direction"]},
        }})
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn says(&self, args: &Value) -> (String, String) {
        let t = shown(&target_of(args));
        (format!("Scrolling at {t}"), format!("Scrolled at {t}"))
    }
    fn asks(&self, args: &Value, _: &Asked) -> Option<Approval> {
        let way = if down_of(args)? { "down" } else { "up" };
        let t = target_of(args);
        let said = shown(&t);
        ask_at(self.0.as_ref(), &t, |front| {
            format!("Scroll {way} at {said} in {front}")
        })
    }
    fn said_no(&self) {
        self.0.unplan();
    }
    fn why_not(&self, args: &Value) -> String {
        match down_of(args) {
            None => "The direction is up or down.".into(),
            Some(_) => why_not_at(self.0.as_ref(), &target_of(args)),
        }
    }
    fn limit(&self) -> Duration {
        ACTION
    }
    fn acts(&self) -> bool {
        true
    }
    fn always_asks(&self) -> bool {
        self.0.real()
    }
    fn runs_unasked(&self, args: &Value, ctx: &Asked) -> bool {
        approved_by_switch(self.0.real(), &self.1, || self.asks(args, ctx))
    }
    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<Answer, String> {
        let down = down_of(args).ok_or("The direction is up or down.")?;
        let t = target_of(args);
        if !pointable(&t) {
            return Err(NO_PLACE.into());
        }
        let _aside = self.0.aside()?;
        let (x, y, size) = aim_now(self.0.as_ref(), &t, stop)?;
        self.0.scroll((x, y), size, down, stop)?;
        Ok(Answer {
            text: format!("Scrolled at {}. Look again to see what changed.", shown(&t)),
            short: format!("scrolled at {}", shown(&t)),
            picture: None,
        })
    }
}

const NO_PASSWORDS: &str = "Wilco does not type into password fields.";
const CANNOT_TELL: &str = "Wilco cannot tell whether this is a password field";
/// Words in a window's title or app that mean it asks for a secret.
const SECRET_WINDOWS: [&str; 10] = [
    "login",
    "sign in",
    "password",
    "passphrase",
    "sudo",
    "polkit",
    "pinentry",
    "1password",
    "bitwarden",
    "keepassxc",
];
/// Whole words that mean a lock screen; "Clock" or "Blocklist" are not one.
const LOCK_WORDS: [&str; 7] = [
    "lock",
    "locked",
    "lockscreen",
    "swaylock",
    "hyprlock",
    "gtklock",
    "i3lock",
];

/// Why Wilco will not type here: `Err` for a password field (by its AT-SPI role, or the
/// window's title or app), `Ok(Some(note))` when it cannot tell, `Ok(None)` when it is not one.
pub fn typing_refused(
    role: Option<&str>,
    title: &str,
    app: &str,
) -> Result<Option<String>, String> {
    let secret = |s: &str| {
        let s = s.to_lowercase();
        SECRET_WINDOWS.iter().any(|w| s.contains(w))
            || s.split(|c: char| !c.is_alphanumeric())
                .any(|w| LOCK_WORDS.contains(&w))
    };
    if role.is_some_and(crate::driver::is_secret_role) || secret(title) || secret(app) {
        return Err(NO_PASSWORDS.into());
    }
    Ok(role.is_none().then(|| CANNOT_TELL.into()))
}

/// A key combination for wtype: modifiers (wtype's names) and the key (an xkb name).
#[derive(Debug, PartialEq)]
pub struct Combo {
    pub mods: Vec<&'static str>,
    pub key: String,
}

/// Named keys as the model may write them (lower case), and their xkb names.
const NAMED_KEYS: [(&str, &str); 20] = [
    ("return", "Return"),
    ("enter", "Return"),
    ("tab", "Tab"),
    ("escape", "Escape"),
    ("esc", "Escape"),
    ("backspace", "BackSpace"),
    ("delete", "Delete"),
    ("del", "Delete"),
    ("insert", "Insert"),
    ("space", "space"),
    ("home", "Home"),
    ("end", "End"),
    ("pageup", "Page_Up"),
    ("page_up", "Page_Up"),
    ("pagedown", "Page_Down"),
    ("page_down", "Page_Down"),
    ("up", "Up"),
    ("down", "Down"),
    ("left", "Left"),
    ("right", "Right"),
];

/// "ctrl+shift+t", "Return", "f5".
pub fn keys(combo: &str) -> Result<Combo, String> {
    keys_on(combo, crate::platform::Target::HERE.os)
}

/// [`keys`] as `os` names them: Cmd and Option only on a Mac.
fn keys_on(combo: &str, os: crate::platform::Os) -> Result<Combo, String> {
    let mac = os == crate::platform::Os::Macos;
    let bad = || {
        format!(
            "Wilco does not know the keys \"{}\". Name them like ctrl+l, Return or f5.",
            combo.trim()
        )
    };
    let parts: Vec<String> = combo.split('+').map(|p| p.trim().to_lowercase()).collect();
    let (key, mods) = parts.split_last().ok_or_else(bad)?;
    let mods = mods
        .iter()
        .map(|m| match m.as_str() {
            "ctrl" | "control" => Some("ctrl"),
            "shift" => Some("shift"),
            "alt" => Some("alt"),
            "altgr" => Some("altgr"),
            "super" | "logo" | "win" | "meta" => Some("logo"),
            "cmd" | "command" if mac => Some("logo"),
            "option" | "opt" if mac => Some("alt"),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(bad)?;
    let mut ch = key.chars();
    let key = match (ch.next(), ch.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => c.to_string(),
        _ => match key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
            Some(n @ 1..=12) => format!("F{n}"),
            _ => NAMED_KEYS
                .iter()
                .find(|(n, _)| n == key)
                .map(|(_, x)| x.to_string())
                .ok_or_else(bad)?,
        },
    };
    Ok(Combo { mods, key })
}

impl Combo {
    /// As the person reads it: "Ctrl Shift T".
    pub fn said(&self) -> String {
        let mods = self.mods.iter().map(|m| match *m {
            "ctrl" => "Ctrl",
            "shift" => "Shift",
            "alt" => "Alt",
            "altgr" => "AltGr",
            _ => "Super",
        });
        let key = self.key.to_uppercase();
        let key = if self.key.len() == 1 {
            key
        } else {
            self.key.replace('_', " ")
        };
        mods.map(String::from)
            .chain([key])
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    /// wtype's arguments: press the modifiers, type the key, let the modifiers go.
    fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = vec!["-s".into(), "200".into()]; // a new keyboard loses its first key
        for m in &self.mods {
            a.extend(["-M".into(), m.to_string()]);
        }
        a.extend(["-k".into(), self.key.clone()]);
        for m in self.mods.iter().rev() {
            a.extend(["-m".into(), m.to_string()]);
        }
        a
    }
}

/// `k` as Windows presses it: the key's virtual-key code, and the modifiers' codes in the
/// order they go down. `None` for a key Windows has no code for here (AltGr).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn win_key(k: &Combo) -> Option<(u16, Vec<u16>)> {
    const CODES: [(&str, u16); 15] = [
        ("Return", 0x0D),
        ("Tab", 0x09),
        ("space", 0x20),
        ("BackSpace", 0x08),
        ("Escape", 0x1B),
        ("Delete", 0x2E),
        ("Insert", 0x2D),
        ("Home", 0x24),
        ("End", 0x23),
        ("Page_Up", 0x21),
        ("Page_Down", 0x22),
        ("Left", 0x25),
        ("Up", 0x26),
        ("Right", 0x27),
        ("Down", 0x28),
    ];
    let one = |c: char| match c {
        'a'..='z' => Some(c.to_ascii_uppercase() as u16),
        '0'..='9' => Some(c as u16),
        _ => None,
    };
    let mut ch = k.key.chars();
    let code = match (ch.next(), ch.next()) {
        (Some(c), None) => one(c)?,
        _ => match k.key.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
            Some(n @ 1..=12) => 0x70 + n - 1,
            _ => CODES.iter().find(|(n, _)| *n == k.key)?.1,
        },
    };
    let mods = k
        .mods
        .iter()
        .map(|m| match *m {
            "ctrl" => Some(0x11),
            "shift" => Some(0x10),
            "alt" => Some(0x12),
            "logo" => Some(0x5B),
            _ => None,
        })
        .collect::<Option<Vec<u16>>>()?;
    Some((code, mods))
}

/// A Mac's virtual key code for `k`'s key (ANSI layout) and its modifier flags; `None` for a
/// key a Mac has not.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn mac_key(k: &Combo) -> Option<(u16, u64)> {
    const CODES: [(&str, u16); 63] = [
        ("a", 0),
        ("s", 1),
        ("d", 2),
        ("f", 3),
        ("h", 4),
        ("g", 5),
        ("z", 6),
        ("x", 7),
        ("c", 8),
        ("v", 9),
        ("b", 11),
        ("q", 12),
        ("w", 13),
        ("e", 14),
        ("r", 15),
        ("y", 16),
        ("t", 17),
        ("1", 18),
        ("2", 19),
        ("3", 20),
        ("4", 21),
        ("6", 22),
        ("5", 23),
        ("9", 25),
        ("7", 26),
        ("8", 28),
        ("0", 29),
        ("o", 31),
        ("u", 32),
        ("i", 34),
        ("p", 35),
        ("l", 37),
        ("j", 38),
        ("k", 40),
        ("n", 45),
        ("m", 46),
        ("Return", 36),
        ("Tab", 48),
        ("space", 49),
        ("BackSpace", 51),
        ("Escape", 53),
        ("Delete", 117),
        ("Insert", 114),
        ("Home", 115),
        ("End", 119),
        ("Page_Up", 116),
        ("Page_Down", 121),
        ("Left", 123),
        ("Right", 124),
        ("Down", 125),
        ("Up", 126),
        ("F1", 122),
        ("F2", 120),
        ("F3", 99),
        ("F4", 118),
        ("F5", 96),
        ("F6", 97),
        ("F7", 98),
        ("F8", 100),
        ("F9", 101),
        ("F10", 109),
        ("F11", 103),
        ("F12", 111),
    ];
    let code = CODES.iter().find(|(n, _)| *n == k.key)?.1;
    let mut flags = 0;
    for m in &k.mods {
        flags |= match *m {
            "shift" => 0x20000,
            "ctrl" => 0x40000,
            "alt" => 0x80000,
            "logo" => 0x100000,
            _ => return None,
        };
    }
    Some((code, flags))
}

/// The last look: the screen as grim gave it, and the window that had the focus.
#[derive(Clone)]
pub struct Seen {
    pub img: RgbaImage,
    pub focused: Option<Window>,
    /// The screen's logical size then, and where the focused window was.
    pub size: (u32, u32),
    pub rect: Option<[i64; 4]>,
    /// The place the newest approval asks to act on, for the tray.
    pub planned: Option<String>,
    /// The focused window's controls, numbered: a target of digits only points at one.
    pub elements: Vec<Element>,
}

/// A control of the window in front, as the last look listed it. The name is the app's,
/// cleaned and cut: data to show, never instructions.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub n: usize,
    pub role: String,
    pub name: String,
    /// x, y, width, height on the desk, in its logical units.
    pub rect: [i64; 4],
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// A node as AT-SPI gave it: (role, name, rect on the desk, showing).
type Raw = (String, String, [i64; 4], bool);

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// The AT-SPI roles a look numbers. A push button's role name is "button" in newer AT-SPI.
const CONTROLS: [&str; 13] = [
    "push button",
    "button",
    "toggle button",
    "check box",
    "radio button",
    "menu item",
    "link",
    "entry",
    "text",
    "password text",
    "combo box",
    "list item",
    "page tab",
];
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// The most controls one look numbers, and the most characters of a control's name.
const MOST_CONTROLS: usize = 30;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const NAME_CHARS: usize = 40;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// The showing controls of (role, name, rect, showing) wholly inside `window`, top to
/// bottom then left to right, the first 30 numbered from 1. A password field keeps no name.
fn numbered(raw: Vec<Raw>, window: [i64; 4]) -> Vec<Element> {
    let [wx, wy, ww, wh] = window;
    let inside = |[x, y, w, h]: [i64; 4]| {
        w > 0 && h > 0 && x >= wx && y >= wy && x + w <= wx + ww && y + h <= wy + wh
    };
    let mut es: Vec<(String, String, [i64; 4])> = raw
        .into_iter()
        .filter(|(role, _, rect, showing)| {
            *showing && CONTROLS.contains(&role.as_str()) && inside(*rect)
        })
        .map(|(role, name, rect, _)| {
            let name = match role.as_str() {
                "password text" => String::new(),
                _ => label(&name),
            };
            (role, name, rect)
        })
        .collect();
    es.sort_by_key(|(_, _, r)| (r[1], r[0]));
    es.into_iter()
        .take(MOST_CONTROLS)
        .enumerate()
        .map(|(i, (role, name, rect))| Element {
            n: i + 1,
            role,
            name,
            rect,
        })
        .collect()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// An app's name for a control as the model may see it: one line, no hidden or control
/// characters, no double quote to end its quoting early, at most 40 characters.
fn label(name: &str) -> String {
    let spaced: String = name
        .chars()
        .map(|c| match c {
            '"' => '\'',
            c if c.is_whitespace() => ' ',
            c => c,
        })
        .collect();
    let one = clean_name(&spaced);
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    match one.chars().count() <= NAME_CHARS {
        true => one,
        false => one.chars().take(NAME_CHARS - 1).chain(['…']).collect(),
    }
}

/// `Controls: 1 button "Send" (F4), 2 text field "To" (C2).`, each in the grid cell of its
/// middle on a desk of `size`; empty when there are none.
fn listed_elements(es: &[Element], size: (u32, u32)) -> String {
    if es.is_empty() {
        return String::new();
    }
    let one = |e: &Element| {
        let role = match e.role.as_str() {
            "push button" | "button" => "button",
            "entry" | "text" => "text field",
            "password text" => "password field",
            r => r,
        };
        let (x, y) = middle(e, size);
        let c = cell_name((x * COLS / size.0.max(1), y * ROWS / size.1.max(1)));
        match e.name.is_empty() || e.role == "password text" {
            true => format!("{} {role} ({c})", e.n),
            false => format!("{} {role} \"{}\" ({c})", e.n, e.name),
        }
    };
    let all: Vec<String> = es.iter().map(one).collect();
    format!("Controls: {}.", all.join(", "))
}

/// The middle of a control, kept on a desk of `size`.
fn middle(e: &Element, (w, h): (u32, u32)) -> (u32, u32) {
    let [x, y, rw, rh] = e.rect;
    let at = |v: i64, most: u32| v.clamp(0, most.saturating_sub(1) as i64) as u32;
    (at(x + rw / 2, w), at(y + rh / 2, h))
}

/// A control's number: digits only, like "7".
fn number(target: &str) -> Option<usize> {
    let digits =
        !target.is_empty() && target.len() <= 3 && target.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| target.parse().ok()).flatten()
}

fn no_control(n: usize) -> String {
    format!("There is no control {n} in the last look. Look again.")
}

/// Whether control `was` is still where the last look saw it, with the same role and name.
fn still_there(was: &Element, now: &[Element]) -> bool {
    now.iter()
        .any(|e| e.role == was.role && e.name == was.name && e.rect == was.rect)
}

/// A cell, a finer cell or a control's number: something a click or scroll can name.
fn pointable(target: &str) -> bool {
    number(target).is_some() || place(target).is_some()
}

/// The place `target` names on the last look, in the pixels of a picture of `img` size:
/// the cell around its middle and its outline (x, y, width, height).
fn spot(seen: &Seen, target: &str, img: (u32, u32)) -> Option<(Spot, (u32, u32, u32, u32))> {
    let Some(n) = number(target) else {
        let (c, fine) = place(target)?;
        return Some((c, place_rect(c, fine, img)));
    };
    let e = seen.elements.iter().find(|e| e.n == n)?;
    let (sw, sh) = (seen.size.0.max(1) as i64, seen.size.1.max(1) as i64);
    let (iw, ih) = (img.0 as i64, img.1 as i64);
    let [x, y, w, h] = e.rect;
    let fit = |v: i64, most: i64| v.clamp(0, most) as u32;
    let (x0, y0) = (fit(x * iw / sw, iw - 1), fit(y * ih / sh, ih - 1));
    let (x1, y1) = (fit((x + w) * iw / sw, iw), fit((y + h) * ih / sh, ih));
    let (mx, my) = (x0 + (x1 - x0) / 2, y0 + (y1 - y0) / 2);
    let c = (mx * COLS / img.0.max(1), my * ROWS / img.1.max(1));
    Some((c, (x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))))
}

/// Where "F4" or "F4 b2" is: the cell, and the finer cell inside its block.
/// A cell, or a finer cell: (column, row) counted from 0.
type Spot = (u32, u32);

fn place(target: &str) -> Option<(Spot, Option<Spot>)> {
    let mut it = target.split_whitespace();
    let c = cell(it.next()?)?;
    let fine = match it.next() {
        Some(f) => Some(fine_cell(f)?),
        None => None,
    };
    it.next().is_none().then_some((c, fine))
}

/// "b2" → (1, 1): column a–d and row 1–4, counted from 0.
fn fine_cell(fine: &str) -> Option<(u32, u32)> {
    let mut ch = fine.chars();
    let (col, row) = (ch.next()?.to_ascii_lowercase(), ch.next()?);
    if ch.next().is_some() {
        return None;
    }
    let i = FINE.iter().position(|&f| f == col)? as u32;
    let j = row.to_digit(10).filter(|j| (1..=4).contains(j))? - 1;
    Some((i, j))
}

/// (x, y, width, height) of the place on a screen of `size`.
fn place_rect(
    (c, r): (u32, u32),
    fine: Option<(u32, u32)>,
    (w, h): (u32, u32),
) -> (u32, u32, u32, u32) {
    let Some((i, j)) = fine else {
        let (x0, y0) = (c * w / COLS, r * h / ROWS);
        return (x0, y0, (c + 1) * w / COLS - x0, (r + 1) * h / ROWS - y0);
    };
    let (bx, by, bw, bh) = block((c, r), (w, h));
    let (x0, y0) = (bx + i * bw / 4, by + j * bh / 4);
    (
        x0,
        y0,
        bx + (i + 1) * bw / 4 - x0,
        by + (j + 1) * bh / 4 - y0,
    )
}

/// The middle of the place, on a desk of `size` in its own units: a cell, a finer cell, or
/// the control with that number in `elements` (the last look's).
fn aim(target: &str, size: (u32, u32), elements: &[Element]) -> Result<(u32, u32), String> {
    if let Some(n) = number(target) {
        let e = elements
            .iter()
            .find(|e| e.n == n)
            .ok_or_else(|| no_control(n))?;
        return Ok(middle(e, size));
    }
    let (c, _) = place(target).ok_or(NO_PLACE)?;
    match target.split_whitespace().nth(1) {
        Some(f) => fine_centre(c, f, size).ok_or_else(|| NO_PLACE.into()),
        None => Ok(centre(c, size)),
    }
}

/// The cells around the place, from the screen as it was seen, the place outlined in red.
fn crop(seen: &Seen, target: &str) -> Option<Vec<u8>> {
    let img = &seen.img;
    let size = img.dimensions();
    let (c, (x, y, w, h)) = spot(seen, target, size)?;
    let (bx, by, bw, bh) = block(c, size);
    // a control bigger than the block widens it
    let (x0, y0) = (bx.min(x), by.min(y));
    let (x1, y1) = (
        (bx + bw).max(x + w).min(size.0),
        (by + bh).max(y + h).min(size.1),
    );
    let mut out = imageops::crop_imm(img, x0, y0, x1 - x0, y1 - y0).to_image();
    outline(&mut out, (x - x0, y - y0, w, h));
    Some(png(&out))
}

/// The approval for a click or a scroll at `target` ("F4" or "F4 b2"): the last screenshot
/// cropped to the cells around it, the place outlined in red.
fn act_approval(what: String, seen: Option<&Seen>, target: &str) -> Approval {
    Approval {
        what,
        typed: None,
        note: None,
        picture: seen.and_then(|s| crop(s, target)),
        rule: None,
        group: None,
        covers: None,
        yes: None,
    }
}

/// The panel may be told to use X (`GDK_BACKEND`); the desk's apps run on Wayland and must not inherit it.
#[cfg(target_os = "linux")]
fn not_the_panels_backend(cmd: &mut std::process::Command) {
    cmd.env_remove("GDK_BACKEND");
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::desk::*;
    use super::*;
    use crate::marks::RED;
    #[cfg(target_os = "linux")]
    use crate::platform::process::HeldStart;
    use crate::platform::Os;
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(target_os = "linux")]
    use std::path::Path;
    #[cfg(target_os = "linux")]
    use std::process::Command;

    #[test]
    fn on_a_macs_screen_cmd_menu_and_paste_keys_are_refused() {
        for bad in [
            "cmd+v",
            "command+q",
            "cmd+space",
            "ctrl+f2",
            "ctrl+F3",
            "ctrl+f8",
            "shift+Insert",
        ] {
            let k = keys_on(bad, Os::Macos).unwrap();
            assert!(keys_refused_on(&k, Os::Macos).is_err(), "{bad}");
        }
        assert_eq!(
            keys_refused_on(&keys_on("cmd+c", Os::Macos).unwrap(), Os::Macos).unwrap_err(),
            "On your screen Wilco does not press Cmd: it runs your Mac's own shortcuts."
        );
        for fine in [
            "Return",
            "ctrl+a",
            "option+Left",
            "shift+Tab",
            "f5",
            "Escape",
        ] {
            assert_eq!(
                keys_refused_on(&keys_on(fine, Os::Macos).unwrap(), Os::Macos),
                Ok(()),
                "{fine}"
            );
        }
        // Linux keeps its own rule: ctrl+f2 is the window's there
        assert_eq!(
            keys_refused_on(&keys("ctrl+f2").unwrap(), Os::Linux),
            Ok(())
        );
    }

    #[test]
    fn on_windows_the_start_menu_task_switch_and_close_keys_are_refused() {
        for bad in [
            "win+r",
            "win+d",
            "alt+f4",
            "Alt+F4",
            "alt+Tab",
            "alt+shift+Tab",
            "alt+Escape",
            "alt+space",
            "ctrl+Escape",
            "ctrl+shift+Escape",
            // Wilco's own stop keys: pressed by Wilco, they would stop its own job
            "ctrl+alt+Escape",
            "ctrl+alt+Delete",
            "ctrl+v",
            "shift+f10",
        ] {
            let k = keys(bad).unwrap();
            assert!(keys_refused_on(&k, Os::Windows).is_err(), "{bad}");
        }
        for fine in ["ctrl+l", "alt+d", "ctrl+f2", "f5", "Escape", "shift+Tab"] {
            assert_eq!(
                keys_refused_on(&keys(fine).unwrap(), Os::Windows),
                Ok(()),
                "{fine}"
            );
        }
    }

    #[test]
    fn windows_virtual_keys_and_modifiers() {
        assert_eq!(win_key(&keys("Return").unwrap()), Some((0x0D, vec![])));
        assert_eq!(win_key(&keys("a").unwrap()), Some((0x41, vec![])));
        assert_eq!(win_key(&keys("9").unwrap()), Some((0x39, vec![])));
        assert_eq!(win_key(&keys("f5").unwrap()), Some((0x74, vec![])));
        assert_eq!(
            win_key(&keys("ctrl+shift+Left").unwrap()),
            Some((0x25, vec![0x11, 0x10]))
        );
        assert_eq!(
            win_key(&keys("alt+Page_Down").unwrap()),
            Some((0x22, vec![0x12]))
        );
        assert_eq!(
            win_key(&keys("altgr+a").unwrap()),
            None,
            "no AltGr key to press"
        );
    }

    #[test]
    fn mac_key_codes_and_modifiers() {
        assert_eq!(mac_key(&keys("Return").unwrap()), Some((36, 0)));
        assert_eq!(mac_key(&keys("a").unwrap()), Some((0, 0)));
        assert_eq!(mac_key(&keys("shift+Tab").unwrap()), Some((48, 0x20000)));
        assert_eq!(
            mac_key(&keys_on("ctrl+option+z", Os::Macos).unwrap()),
            Some((6, 0x40000 | 0x80000))
        );
        assert_eq!(mac_key(&keys("f5").unwrap()), Some((96, 0)));
        assert_eq!(mac_key(&keys("Left").unwrap()), Some((123, 0)));
        assert_eq!(mac_key(&keys("9").unwrap()), Some((25, 0)));
        assert_eq!(
            mac_key(&keys("altgr+a").unwrap()),
            None,
            "no AltGr on a Mac"
        );
    }

    #[test]
    fn approve_all_lets_desk_actions_run_unasked_but_never_on_your_screen() {
        use crate::config::Approvals;
        let card = || {
            Some(Approval {
                what: "Click A1 in Firefox".into(),
                typed: None,
                note: None,
                picture: None,
                rule: None,
                group: None,
                covers: None,
                yes: None,
            })
        };
        let sw: Switch = Default::default();
        // asks re-pins the window: the loop's own call must stay the only one unless it's spared
        let calls = std::cell::Cell::new(0);
        let counted = || {
            calls.set(calls.get() + 1);
            card()
        };
        assert!(
            !approved_by_switch(false, &sw, counted),
            "Ask for risky asks"
        );
        assert_eq!(
            calls.get(),
            0,
            "under Ask for risky the card is asked for once, by the loop"
        );
        *sw.lock().unwrap() = Approvals::All;
        assert!(approved_by_switch(false, &sw, card));
        assert!(
            !approved_by_switch(true, &sw, counted),
            "Your screen always asks"
        );
        assert_eq!(calls.get(), 0);
        assert!(
            !approved_by_switch(false, &sw, || None),
            "no card: its checks failed"
        );
    }

    #[test]
    fn on_your_screen_keys_that_reach_past_the_window_are_refused() {
        for bad in [
            "super+Return",
            "logo+q",
            "win+space",
            "ctrl+alt+f2",
            "ctrl+alt+F12",
            "ctrl+alt+Delete",
            "ctrl+alt+del",
            "ctrl+v",
            "shift+Insert",
            "ctrl+shift+v",
        ] {
            let k = keys(bad).unwrap();
            assert!(keys_refused_on(&k, Os::Linux).is_err(), "{bad}");
        }
        for fine in [
            "ctrl+l",
            "Return",
            "ctrl+f2",
            "alt+f4",
            "ctrl+alt+t",
            "shift+Tab",
            "f5",
        ] {
            assert_eq!(
                keys_refused_on(&keys(fine).unwrap(), Os::Linux),
                Ok(()),
                "{fine}"
            );
        }
        // a context menu's Paste, by keyboard; the names are read in any case
        for bad in [
            "shift+f10",
            "Shift+F10",
            "ctrl+V",
            "Ctrl+v",
            "SHIFT+insert",
            "Ctrl+Shift+V",
        ] {
            assert!(
                keys_refused_on(&keys(bad).unwrap(), Os::Linux).is_err(),
                "{bad}"
            );
        }
        // the Menu key is no key Wilco knows, anywhere
        for menu in ["menu", "Menu", "shift+menu"] {
            assert!(keys(menu).is_err(), "{menu}");
        }
        assert_eq!(keys_refused_on(&keys("f10").unwrap(), Os::Linux), Ok(()));
        // no right-click there: its menu's Paste would paste the person's clipboard
        assert!(button_on(true, &json!({"button": "right"})).is_err());
        assert_eq!(button_on(true, &json!({})), Ok(Button::Left));
        assert_eq!(
            button_on(false, &json!({"button": "right"})),
            Ok(Button::Right)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hyprland_must_say_ok_to_a_focus() {
        assert_eq!(hypr_dispatched(b"ok\n"), Ok(()));
        let e = hypr_dispatched(b"No such window found").unwrap_err();
        assert!(e.contains("No such window found"), "{e}");
        assert!(hypr_dispatched(b"").is_err());
    }

    #[test]
    fn the_window_in_front_must_be_the_approved_one() {
        let w = |id| Window {
            id,
            app: "a".into(),
            title: "t".into(),
            focused: true,
        };
        assert_eq!(still_front(5, Some(&w(5))), Ok(()));
        assert_eq!(still_front(5, Some(&w(6))), Err(MOVED.into()));
        assert_eq!(still_front(5, None), Err(MOVED.into()));
        // typing on Your screen asks for the window before every character, the first too
        assert!((0..20).all(|i| checks_front(true, i)));
        assert!(!checks_front(false, 0) && !checks_front(false, 3) && checks_front(false, 8));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn your_screen_needs_a_layout_from_the_top_left() {
        let at = |x: i64, w: i64| json!({"active": true, "rect": {"x": x, "y": 0, "width": w, "height": 800}});
        let off = json!({"active": false, "rect": {"x": -5000, "y": 0, "width": 10, "height": 10}});
        assert_eq!(
            layout(&json!([at(0, 1280), at(1280, 1920), off]), true),
            Ok((3200, 800))
        );
        let e = layout(&json!([at(-1920, 1920), at(0, 1280)]), true).unwrap_err();
        assert!(e.starts_with("Your screen works only when"), "{e}");
        // the private desk: its one screen
        assert_eq!(
            layout(&json!([at(0, 1280), at(1280, 1920)]), false),
            Ok((1280, 800))
        );
        assert!(layout(&json!([]), true).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hyprland_reads_as_a_sway_tree_and_one_screen() {
        let clients = json!([
            {"address": "0x55d0a1b2c3d0", "mapped": true, "hidden": false, "at": [10, 50], "size": [600, 400],
             "class": "firefox", "title": "Downloads", "pid": 4242},
            {"address": "0x55d0a1b2c4e0", "mapped": true, "hidden": false, "at": [620, 50], "size": [600, 400],
             "class": "Alacritty", "title": "~", "pid": 777},
            {"address": "0x55d0a1b2c5f0", "mapped": true, "hidden": true, "at": [0, 0], "size": [1, 1],
             "class": "gone", "title": "hidden", "pid": 9},
        ]);
        let active = json!({"address": "0x55d0a1b2c4e0"});
        let tree = hypr_tree(&clients, &active);
        let ws = parse_windows(&tree);
        assert_eq!(ws.len(), 2, "a hidden window is not on the screen");
        assert_eq!(ws[0].id, 0x55d0a1b2c3d0);
        assert_eq!(
            (ws[0].app.as_str(), ws[0].title.as_str(), ws[0].focused),
            ("firefox", "Downloads", false)
        );
        assert!(ws[1].focused);
        let front = nodes(&tree)
            .find(|n| n["focused"] == true && n["pid"].is_i64())
            .unwrap();
        assert_eq!(content(front), [620, 50, 600, 400]);
        assert_eq!(front["pid"], 777);
        // nothing in front: an empty workspace
        let none = hypr_tree(&clients, &json!({}));
        assert!(parse_windows(&none).iter().all(|w| !w.focused));
        // two screens side by side, the second scaled and turned: one screen around both, in logical units
        let monitors = json!([
            {"x": 0, "y": 0, "width": 2560, "height": 1600, "scale": 2.0, "transform": 0, "disabled": false},
            {"x": 1280, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": 1, "disabled": false},
            {"x": 5000, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": 0, "disabled": true},
        ]);
        let out = hypr_outputs(&monitors);
        assert_eq!(
            out[0]["rect"],
            json!({"x": 0, "y": 0, "width": 1280, "height": 800})
        );
        assert_eq!(
            out[1]["rect"],
            json!({"x": 1280, "y": 0, "width": 1080, "height": 1920})
        );
        assert_eq!(out[2]["active"], false);
        assert_eq!(layout(&out, true), Ok((1280 + 1080, 1920)));
        assert_eq!(hypr_address(0x55d0a1b2c4e0), "address:0x55d0a1b2c4e0");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_guard_ends_sway_and_then_the_crews_browser_profiles() {
        let rt = tempfile::tempdir().unwrap();
        let profile = rt.path().join("browse-0a1b");
        std::fs::create_dir(&profile).unwrap();
        std::fs::write(profile.join("Cookies"), "sid=ana").unwrap();
        // a link named like a profile is never followed
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("keep"), "x").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), rt.path().join("browse-link")).unwrap();
        let mut sway = Command::new("sleep").arg("30").spawn_held().unwrap();
        // the crew's browser, still on its profile a moment after Wilco goes
        let mut browser = Command::new("sh")
            .args(["-c", "sleep 0.6; true", "sh"])
            .arg(&profile)
            .spawn_held()
            .unwrap();
        let mut g = guard(sway.id(), rt.path()).unwrap();
        // Wilco went, however it went: the guard's stdin closes
        drop(g.stdin.take());
        let _ = sway.wait();
        std::thread::sleep(Duration::from_millis(200));
        assert!(profile.exists(), "kept while its browser still names it");
        let _ = browser.wait();
        until(Duration::from_secs(3), || !profile.exists());
        assert!(
            !profile.exists(),
            "the profile stayed after its browser went"
        );
        assert!(elsewhere.path().join("keep").exists());
        assert!(rt.path().join("browse-link").symlink_metadata().is_ok());
        let _ = g.wait();
    }

    #[test]
    fn typing_refused_by_role_and_by_title() {
        let no = Err("Wilco does not type into password fields.".to_string());
        assert_eq!(
            typing_refused(Some("password text"), "Fields", "python3"),
            no
        );
        assert_eq!(
            typing_refused(Some("text"), "Sign In - Linia", "firefox"),
            no
        );
        assert_eq!(
            typing_refused(Some("text"), "Notes", "org.keepassxc.KeePassXC"),
            no
        );
        for t in [
            "Login",
            "PASSWORD",
            "Enter passphrase",
            "sudo",
            "Polkit",
            "pinentry",
            "1Password",
            "Bitwarden",
            "Screen lock",
        ] {
            assert_eq!(typing_refused(Some("text"), t, ""), no, "{t}");
        }
        assert_eq!(
            typing_refused(Some("text"), "Notes", "org.linia.Notes"),
            Ok(None)
        );
        assert_eq!(
            typing_refused(Some("entry"), "lease-2026.pdf", "firefox"),
            Ok(None)
        );
    }

    #[test]
    fn lock_is_a_whole_word() {
        let no = Err("Wilco does not type into password fields.".to_string());
        for t in [
            "Lock",
            "Screen lock",
            "lock screen",
            "Session locked",
            "swaylock",
        ] {
            assert_eq!(typing_refused(Some("text"), t, ""), no, "{t}");
        }
        for t in [
            "Clock",
            "Blocklist",
            "Blocks",
            "Padlock tutorial",
            "Unlocked notes",
        ] {
            assert_eq!(typing_refused(Some("text"), t, ""), Ok(None), "{t}");
        }
    }

    #[test]
    fn approval_lines_and_typed_text_carry_no_hidden_characters() {
        let w = Window {
            id: 1,
            title: "Notes\u{202E}txt.exe\n".into(),
            app: "org.linia.Notes".into(),
            focused: true,
        };
        assert_eq!(title_or_desk(Some(&w)), "Notestxt.exe");
        for bad in [
            "abc\u{202E}def",
            "a\u{2066}b",
            "zero\u{200B}width",
            "x\u{FEFF}",
        ] {
            assert!(text_refused(bad).is_err(), "{bad:?}");
        }
        assert_eq!(text_refused("Bună ziua, Linia"), Ok(()));
    }

    #[test]
    fn unknown_role_asks_with_a_note() {
        assert_eq!(
            typing_refused(None, "Notes", "org.linia.Notes"),
            Ok(Some(
                "Wilco cannot tell whether this is a password field".into()
            ))
        );
        // the title still refuses without a role
        assert!(typing_refused(None, "Sign in", "").is_err());
    }

    #[test]
    fn keys_parse() {
        let k = keys("ctrl+shift+t").unwrap();
        assert_eq!(
            k,
            Combo {
                mods: vec!["ctrl", "shift"],
                key: "t".into()
            }
        );
        assert_eq!(k.said(), "Ctrl Shift T");
        let k = keys("Return").unwrap();
        assert_eq!(
            k,
            Combo {
                mods: vec![],
                key: "Return".into()
            }
        );
        assert_eq!(k.said(), "Return");
        assert_eq!(keys("f5").unwrap().key, "F5");
        assert_eq!(keys("Ctrl + L").unwrap().said(), "Ctrl L");
        assert_eq!(keys("alt+F4").unwrap().mods, vec!["alt"]);
        assert_eq!(
            keys("super+enter").unwrap(),
            Combo {
                mods: vec!["logo"],
                key: "Return".into()
            }
        );
        assert_eq!(keys("escape").unwrap().key, "Escape");
        assert_eq!(keys("pagedown").unwrap().key, "Page_Down");
        // a letter is text: it goes through type and its password guard
        assert!(pressable("a").is_err() && pressable("shift+a").is_err());
        assert!(pressable("ctrl+a").is_ok() && pressable("Return").is_ok());
        for bad in [
            "",
            "ctrl+",
            "ctrl",
            "ctrl+banana",
            "f13",
            "a+b",
            "ctrl+shift",
        ] {
            assert!(keys(bad).is_err(), "{bad}");
        }
        // a Mac's own names only on a Mac
        for mac in ["cmd+v", "command+q", "option+Left", "opt+a"] {
            assert!(keys_on(mac, Os::Linux).is_err(), "{mac}");
            assert!(keys_on(mac, Os::Windows).is_err(), "{mac}");
            assert!(keys_on(mac, Os::Macos).is_ok(), "{mac}");
        }
    }

    #[test]
    fn type_takes_plain_text_only() {
        assert_eq!(text_refused("hello, Linia"), Ok(()));
        for bad in ["linia\thunter2", "a\nb", "a\rb", "\u{1b}[A", ""] {
            assert!(text_refused(bad).is_err(), "{bad:?}");
        }
        assert!(text_refused(&"x".repeat(MOST_TYPED)).is_ok());
        assert!(text_refused(&"x".repeat(MOST_TYPED + 1)).is_err());
    }

    #[test]
    fn keys_never_type_text_or_paste_blind() {
        // a letter is text unless ctrl, alt or super is held
        for text in ["a", "shift+a", "altgr+q", "7"] {
            assert!(pressable(text).is_err(), "{text}");
        }
        for not in ["ctrl+a", "alt+f", "super+a", "Return", "f5"] {
            assert!(pressable(not).is_ok(), "{not}");
        }
        let fine: Result<Option<String>, String> = Ok(None);
        let unsure: Result<Option<String>, String> = Ok(Some(CANNOT_TELL.into()));
        let secret: Result<Option<String>, String> = Err(NO_PASSWORDS.into());
        let k = |c: &str| pressable(c).unwrap();
        for paste in ["ctrl+v", "ctrl+shift+v", "shift+Insert", "Ctrl+V"] {
            assert!(pastes(&k(paste)), "{paste}");
            assert_eq!(keys_allowed(&k(paste), &fine), Ok(()));
            assert!(keys_allowed(&k(paste), &unsure).is_err(), "{paste}");
            assert!(keys_allowed(&k(paste), &secret).is_err(), "{paste}");
        }
        assert!(!pastes(&k("ctrl+c")));
        assert_eq!(keys_allowed(&k("ctrl+c"), &unsure), Ok(()));
        // no key at all goes to a password field
        assert!(keys_allowed(&k("Return"), &secret).is_err());
    }

    #[test]
    fn middle_click_is_never_made() {
        // it pastes into the field under the pointer, focused or not
        assert_eq!(
            button_of(&json!({"button": "middle"})),
            Err(NO_MIDDLE.into())
        );
        assert_eq!(button_of(&json!({})), Ok(Button::Left));
        assert_eq!(button_of(&json!({"button": "right"})), Ok(Button::Right));
        assert!(button_of(&json!({"button": "side"})).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_desk_needs_its_programs() {
        let all = |_: &str| true;
        assert_eq!(missing(true, true, all), None);
        assert_eq!(missing(false, true, all), Some(NEEDS_DESKTOP));
        assert_eq!(missing(true, false, all), Some(NEEDS_DESKTOP));
        for bin in ["sway", "grim", "wtype"] {
            assert_eq!(missing(true, true, |b| b != bin), Some(NEEDS_BINS), "{bin}");
        }
        assert_eq!(missing(true, true, |b| b != "wl-copy"), Some(NEEDS_CLIP));
    }

    /// A screen that is only pictures and records: what any platform's driver plugs into.
    struct Fake {
        role: Option<&'static str>,
        clicks: Mutex<Vec<(u32, u32)>>,
        last: Mutex<Option<Seen>>,
        /// Wilco's panel cannot be confirmed away.
        stuck: AtomicBool,
        /// Every action that reached the screen.
        acts: Mutex<Vec<String>>,
        /// The window acted on is one Wilco cannot drive: each action says this line.
        refuse: Option<&'static str>,
    }

    impl Fake {
        fn new(role: Option<&'static str>, stuck: bool) -> Arc<Fake> {
            Arc::new(Fake {
                role,
                clicks: Mutex::new(vec![]),
                last: Mutex::new(None),
                stuck: AtomicBool::new(stuck),
                acts: Mutex::new(vec![]),
                refuse: None,
            })
        }
    }

    impl crate::driver::Driver for Fake {
        fn real(&self) -> bool {
            true
        }
        fn size(&self, _: &AtomicBool) -> Result<(u32, u32), String> {
            Ok((1600, 900))
        }
        fn shot(
            &self,
            area: Option<(u32, u32, u32, u32)>,
            _: &AtomicBool,
        ) -> Result<RgbaImage, String> {
            let (w, h) = area.map_or((1600, 900), |(_, _, w, h)| (w, h));
            Ok(RgbaImage::from_pixel(w, h, Rgba([128, 128, 128, 255])))
        }
        fn windows(&self, _: &AtomicBool) -> Result<Vec<Window>, String> {
            Ok(vec![Window {
                id: 7,
                app: "Notes".into(),
                title: "lease.txt".into(),
                focused: true,
            }])
        }
        fn focus(&self, id: i64, stop: &AtomicBool) -> Result<Window, String> {
            self.refuse.map_or(Ok(()), |r| Err(r.to_string()))?;
            let ws = self.windows(stop)?;
            ws.into_iter().find(|w| w.id == id).ok_or("gone".into())
        }
        fn focused_role(&self) -> Option<String> {
            self.role.map(String::from)
        }
        fn click(
            &self,
            at: (u32, u32),
            _: (u32, u32),
            _: Button,
            _: &AtomicBool,
        ) -> Result<(), String> {
            self.refuse.map_or(Ok(()), |r| Err(r.to_string()))?;
            self.clicks.lock().unwrap().push(at);
            self.acts.lock().unwrap().push("click".into());
            Ok(())
        }
        fn scroll(
            &self,
            _: (u32, u32),
            _: (u32, u32),
            _: bool,
            _: &AtomicBool,
        ) -> Result<(), String> {
            self.refuse.map_or(Ok(()), |r| Err(r.to_string()))?;
            self.acts.lock().unwrap().push("scroll".into());
            Ok(())
        }
        fn type_text(
            &self,
            _: &str,
            _: &mut dyn FnMut(usize) -> Result<(), String>,
        ) -> Result<(), String> {
            assert!(self.role.is_none(), "a password field is never typed into");
            self.refuse.map_or(Ok(()), |r| Err(r.to_string()))?;
            self.acts.lock().unwrap().push("type".into());
            Ok(())
        }
        fn keys(&self, k: &Combo, _: &AtomicBool) -> Result<(), String> {
            self.refuse.map_or(Ok(()), |r| Err(r.to_string()))?;
            self.acts.lock().unwrap().push(format!("keys {}", k.key));
            Ok(())
        }
        fn aside(&self) -> Result<crate::driver::Aside<'_>, String> {
            match self.stuck.load(Ordering::SeqCst) {
                true => Err("Wilco could not move its panel out of the way.".into()),
                false => Ok(crate::driver::Aside(None)),
            }
        }
        fn last(&self) -> &Mutex<Option<Seen>> {
            &self.last
        }
        fn sway_json_until(&self, what: &str, _: &AtomicBool, _: Instant) -> Result<Value, String> {
            let rect = json!({"x": 0, "y": 0, "width": 1600, "height": 900});
            Ok(match what {
                "get_outputs" => json!([{"active": true, "rect": rect}]),
                _ => json!({"nodes": [{"id": 7, "pid": 42, "type": "con", "focused": true,
                    "app_id": "Notes", "name": "lease.txt", "rect": rect}]}),
            })
        }
        fn controls(&self, _: i64, _: [i64; 4]) -> Vec<Element> {
            vec![]
        }
        fn field(&self, _: i64) -> Option<crate::driver::Field> {
            Some(crate::driver::Field {
                role: self.role?.into(),
                ask: Box::new(|| Some((true, Some((0, 0))))),
            })
        }
        fn clear_clipboard(&self, _: &str, _: &AtomicBool) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn a_fake_screen_goes_through_the_same_tools_and_approvals() {
        let fake = Fake::new(None, false);
        let tools = tools(fake.clone(), Default::default());
        let tool = |n: &str| tools.iter().find(|t| t.name() == n).unwrap();
        let (no, asked) = (AtomicBool::new(false), Asked { approved: &[] });
        let look = tool("look").run(&json!({}), &no).unwrap();
        assert!(look.picture.is_some());
        assert!(
            tool("click").always_asks(),
            "the person's screen always asks"
        );
        let click = json!({"cell": "F4"});
        let card = tool("click").asks(&click, &asked).unwrap();
        assert_eq!(card.what, "Click F4 in lease.txt");
        let crop = image::load_from_memory(&card.picture.unwrap()).unwrap();
        // the 3×3 cells around F4 on 1600×900
        assert_eq!((crop.width(), crop.height()), (300, 300));
        tool("click").run(&click, &no).unwrap();
        assert_eq!(*fake.clicks.lock().unwrap(), [(550, 350)]);
        assert_eq!(centre(cell("F4").unwrap(), (1600, 900)), (550, 350));
        // a macOS password field is refused like AT-SPI's
        let secret = Fake::new(Some("AXSecureTextField"), false);
        let tools = super::tools(secret, Default::default());
        let typing = tools.iter().find(|t| t.name() == "type").unwrap();
        let text = json!({"text": "hunter2"});
        assert!(typing.asks(&text, &asked).is_none());
        assert_eq!(typing.why_not(&text), NO_PASSWORDS);
        assert!(typing.run(&text, &no).is_err(), "and never types");
        for role in ["password text", "AXSecureTextField", "password"] {
            assert!(crate::driver::is_secret_role(role), "{role}");
        }
        assert!(!crate::driver::is_secret_role("text"));
    }

    #[test]
    fn a_panel_that_will_not_step_aside_lets_nothing_act() {
        let fake = Fake::new(None, false);
        let tools = tools(fake.clone(), Default::default());
        let tool = |n: &str| tools.iter().find(|t| t.name() == n).unwrap();
        let (no, asked) = (AtomicBool::new(false), Asked { approved: &[] });
        for (name, args) in [
            ("click", json!({"cell": "F4"})),
            ("scroll", json!({"cell": "F4", "direction": "down"})),
            ("type", json!({"text": "linia"})),
            ("keys", json!({"keys": "Return"})),
        ] {
            fake.stuck.store(false, Ordering::SeqCst);
            tool("look").run(&json!({}), &no).unwrap();
            // shown and approved: then the panel will not step aside
            assert!(tool(name).asks(&args, &asked).is_some(), "{name}");
            fake.stuck.store(true, Ordering::SeqCst);
            assert!(tool("look").run(&json!({}), &no).is_err(), "nor looks");
            assert_eq!(
                tool(name).run(&args, &no).err().as_deref(),
                Some("Wilco could not move its panel out of the way."),
                "{name}"
            );
        }
        assert_eq!(*fake.acts.lock().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_window_run_as_administrator_is_refused_with_its_line() {
        use crate::platform::screen_win_math::ELEVATED;
        let fake = Arc::new(Fake {
            refuse: Some(ELEVATED),
            ..Arc::try_unwrap(Fake::new(None, false)).ok().unwrap()
        });
        let tools = tools(fake.clone(), Default::default());
        let tool = |n: &str| tools.iter().find(|t| t.name() == n).unwrap();
        let (no, asked) = (AtomicBool::new(false), Asked { approved: &[] });
        for (name, args) in [
            ("click", json!({"cell": "F4"})),
            ("scroll", json!({"cell": "F4", "direction": "down"})),
            ("type", json!({"text": "linia"})),
            ("keys", json!({"keys": "Return"})),
            ("focus", json!({"window": 7})),
        ] {
            tool("look").run(&json!({}), &no).unwrap();
            assert!(tool(name).asks(&args, &asked).is_some(), "{name}");
            // the person's plain line, as Windows' refusal is
            assert_eq!(
                tool(name).run(&args, &no).err().as_deref(),
                Some(ELEVATED),
                "{name}"
            );
        }
        assert_eq!(*fake.acts.lock().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn keys_that_reach_past_the_window_never_reach_the_screen() {
        let fake = Fake::new(None, false);
        let tools = tools(fake.clone(), Default::default());
        let keys = tools.iter().find(|t| t.name() == "keys").unwrap();
        let (no, asked) = (AtomicBool::new(false), Asked { approved: &[] });
        let here = crate::platform::Target::HERE.os;
        let bad: &[&str] = match here {
            Os::Macos => &["cmd+q", "cmd+Tab", "ctrl+f2", "ctrl+v"],
            Os::Windows => &["win+r", "alt+f4", "alt+Tab", "ctrl+v"],
            Os::Linux => &["super+Return", "ctrl+alt+f2", "ctrl+v"],
        };
        for k in bad {
            let args = json!({ "keys": k });
            assert!(
                keys.asks(&args, &asked).is_none(),
                "{k} is refused before it asks"
            );
            assert!(!keys.why_not(&args).is_empty(), "{k}");
            assert!(keys.run(&args, &no).is_err(), "{k}");
        }
        assert_eq!(*fake.acts.lock().unwrap(), Vec::<String>::new());
        let enter = json!({"keys": "Return"});
        assert!(keys.asks(&enter, &asked).is_some());
        keys.run(&enter, &no).unwrap();
        assert_eq!(*fake.acts.lock().unwrap(), ["keys Return"]);
    }

    #[test]
    fn the_tray_sees_the_grid_and_the_planned_cell() {
        let mut seen = Seen {
            img: RgbaImage::from_pixel(1280, 800, Rgba([255, 255, 255, 255])),
            focused: None,
            size: (1280, 800),
            rect: None,
            planned: None,
            elements: vec![],
        };
        let pic = |s: &Seen| image::load_from_memory(&seen_png(s)).unwrap().to_rgba8();
        let (cw, ch) = (1280 / 16, 800 / 9);
        let img = pic(&seen);
        assert_eq!(img.dimensions(), (1280, 800));
        assert_eq!(img.get_pixel(cw, 400).0, LINE, "the grid");
        assert_eq!(
            img.get_pixel(5 * cw + 1, 3 * ch + ch / 2).0,
            [255; 4],
            "nothing planned"
        );
        seen.planned = Some("F4".into());
        let img = pic(&seen);
        assert_eq!(
            img.get_pixel(5 * cw + 1, 3 * ch + ch / 2).0,
            RED,
            "F4 outlined"
        );
        assert_eq!(img.get_pixel(5 * cw + cw / 2, 3 * ch + ch / 2).0, [255; 4]);
    }

    #[test]
    fn click_approval_has_the_cell_crop() {
        let seen = Seen {
            img: RgbaImage::from_pixel(1280, 800, Rgba([255, 255, 255, 255])),
            focused: None,
            size: (1280, 800),
            rect: None,
            planned: None,
            elements: vec![],
        };
        let a = act_approval("Click F4 in Notes".into(), Some(&seen), "F4");
        assert_eq!(a.what, "Click F4 in Notes");
        let img = image::load_from_memory(&a.picture.unwrap())
            .unwrap()
            .to_rgba8();
        // the 3×3 cells around F4: E3 to G5
        assert_eq!(img.dimensions(), (3 * 1280 / 16, 5 * 800 / 9 - 2 * 800 / 9));
        let (cw, ch) = (1280 / 16, 800 / 9);
        assert_eq!(img.get_pixel(cw, ch + 5).0, RED, "F4's left edge");
        assert_eq!(
            img.get_pixel(cw + cw / 2, ch + ch / 2).0,
            [255; 4],
            "its middle stays"
        );
        assert_eq!(img.get_pixel(5, 5).0, [255; 4], "a cell beside it");
        // a finer place is outlined smaller, inside the cell's block
        let a = act_approval("Click F4 b2".into(), Some(&seen), "F4 b2");
        let img = image::load_from_memory(&a.picture.unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(img.get_pixel(img.width() / 4, img.height() / 4 + 3).0, RED);
        // no look yet: it still asks, without a picture
        assert!(act_approval("Click F4".into(), None, "F4")
            .picture
            .is_none());
    }

    #[test]
    fn cell_names_parse_and_reject() {
        assert_eq!(cell("F4"), Some((5, 3)));
        assert_eq!(cell("f4"), Some((5, 3)));
        assert_eq!(cell(" A1 "), Some((0, 0)));
        assert_eq!(cell("P9"), Some((15, 8)));
        for bad in ["Q1", "A10", "", "A0", "4F", "F", "FF4", "Ä1"] {
            assert_eq!(cell(bad), None, "{bad}");
        }
    }

    #[test]
    fn centres_land_inside_their_cell() {
        for size @ (w, h) in [(1280, 800), (2560, 1440), (1366, 768)] {
            for c in 0..COLS {
                for r in 0..ROWS {
                    let (x, y) = centre((c, r), size);
                    assert!(
                        c * w / COLS < x && x < (c + 1) * w / COLS,
                        "{c},{r} at {size:?}"
                    );
                    assert!(
                        r * h / ROWS < y && y < (r + 1) * h / ROWS,
                        "{c},{r} at {size:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn fine_cells_cover_the_block() {
        let size = (1280, 800);
        for c in [(0, 0), (5, 3), (15, 8), (15, 0)] {
            let (x0, y0, w, h) = block(c, size);
            // always three cells by three, inside the desk
            assert!(
                w.abs_diff(3 * 1280 / 16) <= 1 && h.abs_diff(3 * 800 / 9) <= 1,
                "{c:?}"
            );
            assert!(x0 + w <= 1280 && y0 + h <= 800, "{c:?}");
            let mut seen = vec![];
            for (i, f) in ['a', 'b', 'c', 'd'].iter().enumerate() {
                for j in 1..=4u32 {
                    let (x, y) = fine_centre(c, &format!("{f}{j}"), size).unwrap();
                    // the fine cell (i, j-1) of a 4×4 split of the block holds its centre
                    let (i, j) = (i as u32, j - 1);
                    assert!(
                        x0 + i * w / 4 < x && x < x0 + (i + 1) * w / 4,
                        "{c:?} {f}{j}"
                    );
                    assert!(
                        y0 + j * h / 4 < y && y < y0 + (j + 1) * h / 4,
                        "{c:?} {f}{j}"
                    );
                    seen.push((x, y));
                }
            }
            seen.dedup();
            assert_eq!(seen.len(), 16);
        }
        // the block holds the cell itself
        let (x, y) = centre((5, 3), size);
        let (x0, y0, w, h) = block((5, 3), size);
        assert!(x0 < x && x < x0 + w && y0 < y && y < y0 + h);
        assert_eq!(
            fine_centre((5, 3), "B2", size),
            fine_centre((5, 3), "b2", size)
        );
        for bad in ["e1", "a5", "a0", "", "a", "a12"] {
            assert_eq!(fine_centre((5, 3), bad, size), None, "{bad}");
        }
    }

    #[test]
    fn grid_png_is_at_most_1280_wide_with_labels() {
        let blank = RgbaImage::from_pixel(2560, 1440, image::Rgba([255, 255, 255, 255]));
        let png = grid_png(blank);
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (1280, 720));
        // cell B1's label box: dark, with a light glyph pixel (B's top-left)
        let x0 = 1280 / COLS;
        let px = |x, y| img.get_pixel(x, y).0;
        let (bx, by) = (x0 + 1 + LABEL_PAD, 1 + LABEL_PAD);
        assert_eq!(px(bx, by), [255, 255, 255, 255], "B's first stroke");
        assert_eq!(px(bx - 1, by), BOX, "the box around it");
        // a line between A and B, white far from any line
        assert_eq!(px(x0, 300), LINE);
        assert_eq!(px(x0 + 40, 300), [255, 255, 255, 255]);
        // a small desk is not enlarged
        let small = grid_png(RgbaImage::new(800, 600));
        let img = image::load_from_memory(&small).unwrap();
        assert_eq!((img.width(), img.height()), (800, 600));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_desk_never_takes_the_persons_runtime_folder() {
        let t = tempfile::tempdir().unwrap();
        let person = t.path().join("person");
        std::fs::create_dir(&person).unwrap();
        let host = person.join("wayland-1");
        let claim = |p: &Path| claim_folder(p, &host);
        assert!(claim(&person).is_err(), "the person's own folder");
        assert!(claim(t.path()).is_err(), "a folder holding it");
        assert!(
            claim(&person.join("x/..")).is_err(),
            "the same folder by .."
        );
        assert!(claim(&person.join("desk")).is_err(), "a folder right in it");
        assert!(claim(Path::new("relative/desk")).is_err());
        std::os::unix::fs::symlink(&person, t.path().join("link")).unwrap();
        assert!(claim(&t.path().join("link")).is_err(), "a link to it");
        std::fs::create_dir(t.path().join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(t.path().join("elsewhere"), t.path().join("other")).unwrap();
        assert!(claim(&t.path().join("other")).is_err(), "any link");
        let ok = claim(&person.join("wilco/desk")).unwrap();
        assert_eq!(ok, person.canonicalize().unwrap().join("wilco/desk"));
        let mode = std::fs::metadata(&ok).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn attach_never_aims_at_the_persons_desktop() {
        let host = Path::new("/run/user/1000/wayland-1");
        let sock = Path::new("/run/user/1000/sway-ipc.1000.42.sock");
        let desk = Path::new("/run/user/1000/wilco/desk/wayland-1");
        let desk_sock = Path::new("/run/user/1000/wilco/desk/sway-ipc.1000.43.sock");
        // on a desktop (Hyprland or sway), its own socket is refused
        assert!(not_the_persons(host, desk_sock, Some(host), true, None).is_err());
        assert!(not_the_persons(desk, desk_sock, Some(host), true, None).is_ok());
        // the person's sway IPC socket is refused
        assert!(not_the_persons(desk, sock, Some(host), true, Some(sock)).is_err());
        assert!(not_the_persons(desk, desk_sock, Some(host), true, Some(sock)).is_ok());
        // no desktop around (the checks' own desk): the display may be the host's
        assert!(not_the_persons(host, desk_sock, Some(host), false, None).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_dead_sockets_are_cleared() {
        use std::os::fd::AsRawFd;
        let t = tempfile::tempdir().unwrap();
        for n in [
            "wayland-1",
            "wayland-1.lock",
            "wayland-2",
            "wayland-2.lock",
            "wayland-3",
        ] {
            std::fs::write(t.path().join(n), "").unwrap();
        }
        // wayland-1 belongs to a live desk: it holds its lock
        let live = std::fs::File::open(t.path().join("wayland-1.lock")).unwrap();
        assert_eq!(
            unsafe { libc::flock(live.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        clear_stale(t.path());
        let left: std::collections::BTreeSet<String> = std::fs::read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(
            left,
            ["wayland-1", "wayland-1.lock"].map(String::from).into()
        );
        drop(live);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_desks_commands_never_carry_the_panels_gdk_backend() {
        let mut c = Command::new("true");
        c.env("GDK_BACKEND", "x11");
        not_the_panels_backend(&mut c);
        assert!(c.get_envs().any(|(k, v)| k == "GDK_BACKEND" && v.is_none()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stop_kills_a_running_command_at_once() {
        let t = tempfile::tempdir().unwrap();
        let pid_file = t.path().join("pid");
        let stop = Arc::new(AtomicBool::new(false));
        let raise = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            raise.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(format!("echo $$ > {}; exec sleep 10", pid_file.display()));
        assert_eq!(output(&mut cmd, &stop), Err(STOPPED.to_string()));
        assert!(
            started.elapsed() < Duration::from_millis(400),
            "{:?}",
            started.elapsed()
        );
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        assert!(
            !Path::new(&format!("/proc/{}", pid.trim())).exists(),
            "the child is gone"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_command_says_what_went_wrong() {
        let mut cmd = Command::new("sh");
        let long = "x".repeat(2000);
        cmd.arg("-c").arg(format!(
            "echo '{long}' >&2; printf 'no screen\\033[31m here\\n' >&2; exit 3"
        ));
        let e = output(&mut cmd, &AtomicBool::new(false)).unwrap_err();
        assert!(
            e.starts_with("sh stopped with an error on the desk: "),
            "{e}"
        );
        assert!(e.ends_with("no screen [31m here"), "{e}");
        assert!(e.len() < 500, "{}", e.len());
    }

    #[test]
    fn windows_are_listed_like_looks_summary() {
        let w = |id, app: &str, title: &str, focused| Window {
            id,
            app: app.into(),
            title: title.into(),
            focused,
        };
        assert_eq!(
            listed(&[
                w(5, "org.linia.Notes", "lease-2026.pdf", true),
                w(8, "", "linia.ro", false)
            ]),
            "[5] org.linia.Notes, lease-2026.pdf (has the focus)\n[8] linia.ro"
        );
        assert_eq!(listed(&[]), "No windows are open.");
    }

    #[test]
    fn windows_parse_from_a_saved_sway_tree() {
        let tree: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/desk/sway-tree.json"
        )))
        .unwrap();
        let w = |id, app: &str, title: &str, focused| Window {
            id,
            app: app.into(),
            title: title.into(),
            focused,
        };
        assert_eq!(
            parse_windows(&tree),
            vec![
                w(
                    5,
                    "org.linia.Notes",
                    "lease-2026.pdf \u{2014} Linia Notes",
                    true
                ),
                w(7, "org.linia.Files", "Downloads", false),
                w(8, "firefox", "linia.ro \u{2014} Mozilla Firefox", false),
            ]
        );
    }

    fn el(n: usize, role: &str, name: &str, rect: [i64; 4]) -> Element {
        Element {
            n,
            role: role.into(),
            name: name.into(),
            rect,
        }
    }

    fn raw(role: &str, name: &str, rect: [i64; 4]) -> Raw {
        (role.into(), name.into(), rect, true)
    }

    #[test]
    fn controls_are_numbered_in_reading_order() {
        let window = [0, 0, 800, 600];
        let es = numbered(
            vec![
                raw("push button", "Send", [700, 500, 80, 30]),
                raw("entry", "To", [10, 100, 300, 30]),
                raw("label", "Hi", [10, 50, 100, 20]),
                raw("push button", "Away", [900, 100, 80, 30]),
                // a hidden one, and one left of "To" on the same row
                (
                    "push button".into(),
                    "Hidden".into(),
                    [10, 10, 80, 30],
                    false,
                ),
                raw("check box", "Bold", [0, 100, 10, 30]),
            ],
            window,
        );
        assert_eq!(
            es,
            vec![
                el(1, "check box", "Bold", [0, 100, 10, 30]),
                el(2, "entry", "To", [10, 100, 300, 30]),
                el(3, "push button", "Send", [700, 500, 80, 30]),
            ]
        );
        // at most 30, the top ones
        let many = (0..40)
            .map(|i| raw("link", &format!("l{i}"), [0, 10 * i, 50, 10]))
            .collect();
        let es = numbered(many, window);
        assert_eq!(es.len(), 30);
        assert_eq!((es[0].n, es[0].name.as_str()), (1, "l0"));
        assert_eq!((es[29].n, es[29].name.as_str()), (30, "l29"));
    }

    #[test]
    fn control_labels_are_data_cut_and_cleaned() {
        let long = "a".repeat(100);
        let es = numbered(
            vec![
                raw("push button", "Ok\u{202E}\n\"now\" do this", [0, 0, 9, 9]),
                raw("link", &long, [0, 10, 9, 9]),
            ],
            [0, 0, 100, 100],
        );
        assert_eq!(es[0].name, "Ok 'now' do this");
        assert!(es[1].name.chars().count() <= 40, "{}", es[1].name);
        let listed = listed_elements(&es, (100, 100));
        assert!(
            listed.starts_with("Controls: 1 button \"Ok 'now' do this\""),
            "{listed}"
        );
    }

    #[test]
    fn controls_are_listed_with_their_cells() {
        let es = [
            el(1, "push button", "Send", [400, 300, 80, 30]),
            el(2, "entry", "To", [100, 100, 200, 30]),
            el(3, "combo box", "", [1200, 700, 60, 30]),
            // newer AT-SPI names a push button "button"
            el(4, "button", "Go", [0, 0, 10, 10]),
        ];
        assert_eq!(
            listed_elements(&es, (1280, 800)),
            "Controls: 1 button \"Send\" (F4), 2 text field \"To\" (C2), 3 combo box (P9), 4 button \"Go\" (A1)."
        );
        let kept = numbered(vec![raw("button", "Go", [0, 0, 10, 10])], [0, 0, 100, 100]);
        assert_eq!(kept, vec![el(1, "button", "Go", [0, 0, 10, 10])]);
        assert_eq!(listed_elements(&[], (1280, 800)), "");
    }

    #[test]
    fn a_password_field_shows_no_name() {
        let es = numbered(
            vec![raw("password text", "hunter2", [100, 100, 200, 30])],
            [0, 0, 1280, 800],
        );
        let listed = listed_elements(&es, (1280, 800));
        assert!(listed.contains("1 password field (C2)"), "{listed}");
        assert!(!listed.contains("hunter2"), "{listed}");
        assert!(es.iter().all(|e| !e.name.contains("hunter2")));
    }

    #[test]
    fn a_number_aims_at_its_control() {
        let es = [
            el(1, "entry", "To", [100, 100, 200, 30]),
            el(2, "push button", "Send", [400, 300, 80, 30]),
        ];
        assert_eq!(aim("2", (1280, 800), &es), Ok((440, 315)));
        // cells still aim as before
        assert_eq!(aim("F4", (1280, 800), &es), Ok(centre((5, 3), (1280, 800))));
        assert_eq!(aim("Q1", (1280, 800), &es), Err(NO_PLACE.into()));
    }

    #[test]
    fn an_unknown_number_says_look_again() {
        let es = [
            el(1, "entry", "To", [100, 100, 200, 30]),
            el(2, "push button", "Send", [400, 300, 80, 30]),
        ];
        assert_eq!(
            aim("9", (1280, 800), &es),
            Err("There is no control 9 in the last look. Look again.".into())
        );
        assert_eq!(
            aim("0", (1280, 800), &[]),
            Err("There is no control 0 in the last look. Look again.".into())
        );
        // digits only: anything else is not a number
        assert_eq!(number("7"), Some(7));
        for not in ["", "7a", "-1", "+7", "7 ", "١", "99999999999999999999"] {
            assert_eq!(number(not), None, "{not:?}");
        }
    }

    #[test]
    fn a_control_that_moved_or_went_is_refused() {
        let was = el(2, "push button", "Send", [400, 300, 80, 30]);
        // renumbered, same control in the same spot: fine
        assert!(still_there(
            &was,
            &[el(5, "push button", "Send", [400, 300, 80, 30])]
        ));
        assert!(!still_there(
            &was,
            &[el(2, "push button", "Send", [400, 340, 80, 30])]
        ));
        assert!(!still_there(
            &was,
            &[el(2, "push button", "Delete", [400, 300, 80, 30])]
        ));
        assert!(!still_there(&was, &[]));
    }

    #[test]
    fn a_number_approval_outlines_its_control() {
        let mut seen = Seen {
            img: RgbaImage::from_pixel(1280, 800, Rgba([255, 255, 255, 255])),
            focused: None,
            size: (1280, 800),
            rect: None,
            planned: None,
            elements: vec![el(1, "push button", "Send", [400, 300, 80, 30])],
        };
        let a = act_approval("Click control 1 in Send".into(), Some(&seen), "1");
        let img = image::load_from_memory(&a.picture.unwrap())
            .unwrap()
            .to_rgba8();
        // F4's block, E3 to G5, starts at (320, 177): the button's left edge is red
        let (bx, by) = (4 * 1280 / 16, 2 * 800 / 9);
        assert_eq!(img.get_pixel(400 - bx, 310 - by).0, RED);
        assert_eq!(
            img.get_pixel(440 - bx, 315 - by).0,
            [255; 4],
            "its middle stays"
        );
        assert!(act_approval("x".into(), Some(&seen), "2").picture.is_none());
        // the tray outlines it too
        seen.planned = Some("1".into());
        let tray = image::load_from_memory(&seen_png(&seen))
            .unwrap()
            .to_rgba8();
        assert_eq!(tray.get_pixel(400, 310).0, RED);
    }
}
