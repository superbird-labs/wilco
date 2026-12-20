// The Workshop's files and code panes (s16 A, C): the tree with this job's marks, and a
// code view that follows the crew member's edits as they are drafted. File names, file
// text, diffs and the model's drafts are untrusted: they only ever become text nodes.
// Live pieces change things in place, so a focused row or button keeps the keys.
import { icl } from './icons.js';
import { tip } from '../look/icons.js';
import { nameOf } from './crew.js';
import { highlight, langOf } from './highlight.js';

const LINES = 5000;
// a draft repaints often: only this many rows around the caret
const WINDOW = 600;
// past this a line is left plain, so one line cannot become a flood of spans
const LONG = 2000;
const ROWS = 1000;
const EDITS = new Set(['write_file', 'edit_file']);
const KEYS = new Set(['path', 'text', 'old', 'new']);
const ESC = { n: '\n', t: '\t', r: '\r', b: '\b', f: '\f', '"': '"', '\\': '\\', '/': '/' };
const PINNED = 'Pinned. Edit here, Ctrl S saves';
const DIRTY = 'Save with Ctrl S or leave with Esc first.';
const STALE = 'The crew changed this file since you pinned it. Press Esc to see its version.';
const STALE_HEAD = 'Changed since you pinned it. Esc shows its version.';

const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); e.append(...kids); return e; };
const hhmm = s => new Date(s * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });
const clean = p => String(p ?? '').replace(/^(\.\/)+/, '');
const plural = (n, one) => `${n} ${one}${n === 1 ? '' : 's'}`;
const base = p => p.split('/').pop();
/* a file's lines; the newline at its end makes no line of its own */
const lineList = t => (t.endsWith('\n') ? t.slice(0, -1) : t).split('\n');
const sha = async t => [...new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(t)))].map(b => b.toString(16).padStart(2, '0')).join('');
const counts = c => [c.added && `+${c.added}`, c.removed && `−${c.removed}`].filter(Boolean).join(' ') || 'changed';

/* The tool call's arguments so far, from JSON that may stop anywhere: the string values
   of path, text, old and new, an unfinished one decoded up to its last whole escape. */
export function partialArgs(raw) {
  const s = String(raw ?? ''), out = {};
  let i = 0;
  const ws = () => { while (i < s.length && /\s/.test(s[i])) i++; };
  // the string at s[i] (a quote): its text, and whether it closed
  const str = () => {
    let t = '';
    i++;
    while (i < s.length) {
      const c = s[i];
      if (c === '"') { i++; return [t, true]; }
      if (c !== '\\') { t += c; i++; continue; }
      const e = s[i + 1];
      if (e === 'u') {
        const h = s.slice(i + 2, i + 6);
        if (!/^[0-9a-fA-F]{4}$/.test(h)) break;
        const cp = parseInt(h, 16);
        if (cp >= 0xd800 && cp < 0xdc00) {
          const rest = s.slice(i + 6, i + 12);
          if (/^\\u[dD][c-fC-F][0-9a-fA-F]{2}$/.test(rest)) { t += String.fromCharCode(cp, parseInt(rest.slice(2), 16)); i += 12; continue; }
          // the second half may still be on its way
          if (rest.length < 6 && /^(\\(u([dD]([c-fC-F][0-9a-fA-F]{0,2})?)?)?)?$/.test(rest)) break;
        }
        t += String.fromCharCode(cp);
        i += 6;
        continue;
      }
      if (!(e in ESC)) break;
      t += ESC[e];
      i += 2;
    }
    return [t, false];
  };
  ws();
  if (s[i] !== '{') return out;
  i++;
  for (;;) {
    ws();
    if (s[i] !== '"') return out;
    const [k, closed] = str();
    ws();
    if (!closed || s[i] !== ':') return out;
    i++;
    ws();
    if (s[i] === '"') {
      const [v, done] = str();
      if (KEYS.has(k)) out[k] = v;
      if (!done) return out;
    } else {
      // a number, true, an object…: skipped to the next comma at this depth
      let depth = 0;
      while (i < s.length) {
        const c = s[i];
        if (c === '"') { if (!str()[1]) return out; continue; }
        if (c === '{' || c === '[') depth++;
        else if (c === '}' || c === ']') { if (!depth) break; depth--; } else if (c === ',' && !depth) break;
        i++;
      }
    }
    ws();
    if (s[i] !== ',') return out;
    i++;
  }
}

/* A unified diff as rows: removed lines with their old number, added and kept ones with the new. */
export function diffRows(text) {
  const rows = [];
  let o = 0, n = 0, end = 1, inHunk = false;
  for (const l of text.split('\n')) {
    const h = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(l);
    if (h) {
      [o, n] = [+h[1], +h[2]];
      if (n > end) rows.push({ gap: true, text: `${plural(n - end, 'line')} the same` });
      inHunk = true;
      continue;
    }
    if (l.startsWith('diff ')) inHunk = false;
    if (!inHunk) { if (l.startsWith('Binary files')) rows.push({ gap: true, text: 'Not text, so no lines to show.' }); continue; }
    const c = l[0], t = l.slice(1);
    if (c === '-') rows.push({ no: o++, m: '−', cls: 'del', text: t });
    else if (c === '+') rows.push({ no: n++, m: '+', cls: 'add', text: t });
    else if (c === ' ') { rows.push({ no: n++, text: t }); o++; }
    end = n;
  }
  return rows;
}

/* rows as the code view's lines, coloured as `lang`, at most LINES of them */
export function codeRows(rows, lang) {
  const out = rows.slice(0, LINES).map(r => {
    const tx = el('span', { className: 'tx' });
    if (r.gap || r.text.length > LONG) tx.textContent = r.text; else tx.append(highlight(r.text, lang));
    if (r.car) tx.append(el('span', { className: 'car' }));
    return el('div', { className: r.gap ? 'cl gap' : `cl ${r.cls ?? ''}`.trim() },
      el('span', { className: 'no', textContent: r.no ?? '' }), el('span', { className: 'm', textContent: r.gap ? '⋯' : r.m ?? '' }), tx);
  });
  if (rows.length > LINES) out.push(el('div', { className: 'cl gap' }, el('span', { className: 'no' }), el('span', { className: 'm' }), el('span', { className: 'tx', textContent: `and ${rows.length - LINES} more lines` })));
  return out;
}

export function setupCode({ tree, view, invoke }) {
  // ---- files ----
  const box = el('div', { className: 'tree' });
  const noteB = el('b'), noteS = el('span');
  const note = el('div', { className: 'fnote' }, noteB, noteS);
  tree.replaceChildren(el('div', { className: 'ph' }, el('b', { textContent: 'Files' })), box, note);
  // path → { wrap, row, kids, dir, ignored, open }
  const nodes = new Map();
  let changed = new Map(), savedAt = null, live = null;

  // ---- code ----
  const pathEl = el('b', { className: 'path' }), st = el('span', { className: 'st' });
  const fic = icl('fcode');
  const follow = el('button', { type: 'button', className: 'b-btn b-quiet follow' });
  const pin = el('button', { type: 'button', className: 'hb pin' }, icl('pin'));
  const difft = el('button', { type: 'button', className: 'hb difft' }, icl('diff'));
  // under the buttons: the pane clips what goes above
  tip(pin, 'Pin this file', '', 'under end');
  tip(difft, 'Show the changes', '', 'under end');
  const code = el('div', { className: 'code', tabIndex: -1 });
  const said = el('p', { className: 'said' });
  said.setAttribute('aria-live', 'polite');
  // the pinned file's editor, there only while pinned
  const ta = el('textarea', { className: 'edit', spellcheck: false });
  view.replaceChildren(el('div', { className: 'ph' }, fic, pathEl, st, el('span', { className: 'grow' }), follow, pin, difft), said, code);

  let crew = '', following = true, pinned = false;
  // the pinned editor: the text it started from (or last saved), a save on its way, and whether the file moved under it
  let pinnedText = null, saving = null, stale = false;
  // what the view shows when no draft does: { kind: none|file|diff|said, path, text }
  let shown = { kind: 'none' };
  // index → { name, raw, args, path, step, waiting, line }; the one shown
  const drafts = new Map();
  let current = null, latest = null;
  // files read for an edit's surroundings
  const cache = new Map();
  // each new picture bumps it, so a late read never paints over a newer one
  let seq = 0;

  const follows = () => following && !pinned;
  // what Ctrl S writes: a textarea holds only \n, so a file with CRLF gets them back
  const edited = () => (pinnedText?.includes('\r\n') ? ta.value.replace(/\r?\n/g, '\r\n') : ta.value);

  function marks(path, n) {
    const c = changed.get(path);
    n.row.classList.toggle('chg', !!c);
    n.row.classList.toggle('live', path === live);
    n.row.classList.toggle('on', path === (current?.path ?? shown.path));
    if (n.dir) return;
    let dc = n.row.querySelector('.dc'), you = n.row.querySelector('.you');
    if (c && !dc) n.row.append(dc = el('span', { className: 'dc' }));
    if (!c) dc?.remove(); else dc.textContent = counts(c);
    if (c?.you && !you) {
      you = el('span', { className: 'you', title: 'You edited it' }, icl('user'));
      n.row.querySelector('.nm').after(you);
    }
    if (!c?.you) you?.remove();
  }
  const markAll = () => { for (const [p, n] of nodes) marks(p, n); };

  function drawNote() {
    const all = [...changed.values()], job = all.filter(c => c.job), you = all.filter(c => c.you);
    note.hidden = !job.length;
    noteB.textContent = `${plural(job.length, 'file')} changed in this job`;
    const who = you.length && (you.length === 1 ? base(you[0].path) : `${base(you[0].path)} and ${you.length - 1} more`);
    noteS.textContent = who ? `You also edited ${who} while it ran.` : savedAt != null ? `Saved as they were at ${hhmm(savedAt)}, so Undo can put them back.` : '';
    noteS.hidden = !noteS.textContent;
  }

  function nodeFor(path, e, depth) {
    let n = nodes.get(path);
    if (n) return n;
    // an ignored folder is listed dim and never opened, so it is no button
    const row = el(e.dir && e.ignored ? 'div' : 'button', { className: 'fr' });
    if (row.tagName === 'BUTTON') row.type = 'button';
    row.dataset.path = path;
    row.style.setProperty('--d', String(depth));
    if (e.ignored) row.classList.add('ign');
    const name = el('span', { className: 'nm', textContent: e.name });
    n = { row, dir: e.dir, ignored: e.ignored, open: false, wrap: el('div', { className: 'node' }, row) };
    if (e.dir) {
      const ch = icl('chevr');
      ch.classList.add('ch');
      row.append(ch, icl('folder'), name);
      n.kids = el('div', { className: 'kids' });
      n.wrap.append(n.kids);
      if (!e.ignored) row.setAttribute('aria-expanded', 'false');
    } else row.append(icl(langOf(path) ? 'fcode' : 'file'), name);
    if (!e.ignored || !e.dir) row.addEventListener('click', () => (e.dir ? (n.open ? shut(path, n) : expand(path, n)) : pick(path)));
    nodes.set(path, n);
    marks(path, n);
    return n;
  }

  // a folder's place in the list: kept rows stay where they are, new ones go in between
  function reconcile(parent, kids) {
    kids.forEach((k, i) => { if (parent.children[i] !== k) parent.insertBefore(k, parent.children[i] ?? null); });
    while (parent.children.length > kids.length) parent.lastElementChild.remove();
  }
  const forgetUnder = (path, keep = new Set()) => {
    for (const p of [...nodes.keys()]) if (p.startsWith(`${path ? `${path}/` : ''}`) && p !== path && ![...keep].some(k => p === k || p.startsWith(`${k}/`))) nodes.delete(p);
  };

  async function list(path) {
    const n = path ? nodes.get(path) : null, into = n ? n.kids : box;
    let entries;
    try { entries = await invoke('workshop_tree', { path }); } catch (e) {
      return reconcile(into, [el('p', { className: 'more', textContent: String(e) })]);
    }
    if (n && !n.open) return;
    const depth = path ? path.split('/').length : 0;
    const at = name => (path ? `${path}/${name}` : name);
    const kept = entries.slice(0, ROWS).map(e => nodeFor(at(e.name), e, depth));
    const kids = kept.map(k => k.wrap);
    if (entries.length > ROWS) kids.push(el('p', { className: 'more', textContent: `and ${entries.length - ROWS} more` }));
    reconcile(into, kids);
    forgetUnder(path, new Set(entries.slice(0, ROWS).map(e => at(e.name))));
  }
  function expand(path, n) {
    n.open = true;
    n.row.setAttribute('aria-expanded', 'true');
    n.row.children[1].replaceWith(icl('fopen'));
    return list(path);
  }
  function shut(path, n) {
    n.open = false;
    n.row.setAttribute('aria-expanded', 'false');
    n.row.children[1].replaceWith(icl('folder'));
    n.kids.replaceChildren();
    forgetUnder(path);
  }
  // opens the folders down to `path`, and lists its folder again when it is new there
  async function reveal(path) {
    const parts = path.split('/');
    for (let i = 1; i < parts.length; i++) {
      const a = parts.slice(0, i).join('/'), n = nodes.get(a);
      if (!n || !n.dir || n.ignored) return;
      if (!n.open) await expand(a, n);
    }
    const up = parts.slice(0, -1).join('/');
    if (!nodes.has(path) && (!up || nodes.get(up)?.open)) await list(up);
  }
  const setLive = p => { live = p; markAll(); };

  // ---- the code view ----
  function scrollTo(row, start) {
    if (!row) return;
    const top = row.offsetTop, h = code.clientHeight;
    if (start) code.scrollTop = top - 8;
    else if (top < code.scrollTop || top > code.scrollTop + h - 40) code.scrollTop = top - h / 3;
  }

  function paint(rows, lang) {
    code.replaceChildren(...codeRows(rows, lang));
  }

  function head() {
    const p = current ? current.path : shown.path;
    fic.style.setProperty('visibility', p ? 'visible' : 'hidden');
    pathEl.textContent = p ?? '';
    const drafting = !!current;
    st.className = drafting || (pinned && stale) ? 'st lv' : 'st';
    st.textContent = drafting ? (current.waiting ? 'Waiting for your yes' : `Writing line ${current.line}`)
      : pinned ? (stale ? STALE_HEAD : PINNED)
        : shown.kind === 'diff' ? (savedAt != null ? `Changes since ${hhmm(savedAt)}` : 'Changes in this job') : '';
    follow.hidden = !crew;
    follow.replaceChildren(icl('eye'), `${following ? 'Following' : 'Follow'} ${crew}`);
    follow.setAttribute('aria-pressed', String(following));
    // a focused button about to hide hands the keys on first
    const hide = (b, h) => { if (h && b === document.activeElement) (follow.hidden ? code : follow).focus(); b.hidden = h; };
    hide(pin, drafting || !(pinned || shown.kind === 'file'));
    pin.setAttribute('aria-pressed', String(pinned));
    hide(difft, drafting || pinned || !p || !changed.has(p) || !['file', 'diff'].includes(shown.kind));
    difft.setAttribute('aria-pressed', String(shown.kind === 'diff'));
    markAll();
  }

  function showFile(path, text, from) {
    seq++;
    current = null;
    shown = { kind: 'file', path, text };
    said.textContent = '';
    paint(lineList(text).map((t, i) => ({ no: i + 1, text: t })), langOf(path));
    code.scrollTop = 0;
    if (from > 1) scrollTo(code.children[from - 1], true);
    head();
  }
  function showSaid(path, text) {
    seq++;
    current = null;
    shown = { kind: 'said', path };
    code.replaceChildren();
    said.textContent = String(text);
    head();
  }
  async function openFile(path, from) {
    const t = ++seq;
    let f;
    try { f = await invoke('workshop_read', { path }); } catch (e) { if (t === seq) showSaid(path, e); return; }
    if (t !== seq) return;
    if (f.binary) return showSaid(path, `${path} is not text, so it is not shown here.`);
    showFile(f.path ?? path, f.text, from);
  }
  async function openDiff(path) {
    const t = ++seq;
    let d;
    try { d = await invoke('workshop_diff', { path }); } catch (e) { if (t === seq) showSaid(path, e); return; }
    if (t !== seq) return;
    current = null;
    shown = { kind: 'diff', path };
    const rows = diffRows(String(d ?? ''));
    said.textContent = rows.length ? '' : 'No changes since the project was saved.';
    paint(rows, langOf(path));
    code.scrollTop = 0;
    head();
  }

  // the draft over the file: for an edit, the file around it with the old lines kept and the new ones growing
  function drawDraft(d) {
    const cls = d.waiting ? 'ghost' : 'live', a = d.args;
    const file = cache.get(d.path), at = d.name === 'edit_file' && typeof file === 'string' && a.old ? file.indexOf(a.old) : -1;
    // an edit shows nothing until its old text is found in the file (Edited settles it anyway)
    if (d.name === 'edit_file' && at < 0) return;
    seq++;
    current = d;
    said.textContent = '';
    let rows;
    if (d.name === 'write_file') {
      rows = (a.text ?? '').split('\n').map((t, i) => ({ no: i + 1, m: '+', cls, text: t }));
      d.line = rows.length;
    } else {
      const old = a.old;
      const before = file.slice(0, at).split('\n'), pre = before.pop(), start = before.length + 1;
      const after = file.slice(at + old.length), nl = after.indexOf('\n');
      const post = nl < 0 ? after : after.slice(0, nl);
      const rest = nl < 0 ? [] : lineList(after.slice(nl + 1));
      const oldL = (pre + old + post).split('\n');
      const newL = a.new === undefined ? [] : (pre + a.new).split('\n');
      rows = [
        ...before.map((t, i) => ({ no: i + 1, text: t })),
        ...oldL.map((t, i) => ({ no: start + i, m: '−', cls: 'del', text: t })),
        ...newL.map((t, i) => ({ no: start + i, m: '+', cls, text: t })),
        ...rest.map((t, i) => ({ no: start + newL.length + i, text: t })),
      ];
      d.line = start + Math.max(newL.length, 1) - 1;
      d.mark = before.length + oldL.length + Math.max(newL.length, 1) - 1;
    }
    let mark = d.name === 'write_file' ? rows.length - 1 : d.mark;
    if (!d.waiting && rows[mark] && rows[mark].cls === cls) rows[mark].car = true;
    if (rows.length > WINDOW) {
      const from = Math.max(0, Math.min(mark - WINDOW / 2, rows.length - WINDOW)), left = rows.length - from - WINDOW;
      rows = [...(from ? [{ gap: true, text: `${plural(from, 'line')} above` }] : []), ...rows.slice(from, from + WINDOW), ...(left ? [{ gap: true, text: `and ${left} more lines` }] : [])];
      mark = mark - from + (from ? 1 : 0);
    }
    paint(rows, langOf(d.path));
    scrollTo(code.children[mark]);
    head();
  }

  function forget(d) {
    for (const [k, x] of drafts) if (x === d) drafts.delete(k);
    if (live === d.path && ![...drafts.values()].some(x => x.path === d.path)) setLive(null);
  }
  const byStep = id => [...drafts.values()].find(d => d.step === id);
  // the view after a draft goes: the file as it is now
  function settle(path, then) {
    cache.delete(path);
    for (const d of [...drafts.values()]) if (d.path === path) forget(d);
    const was = current?.path === path;
    if (was) current = null;
    if (pinned) return head();
    if (follows() || was || (shown.path === path && shown.kind === 'file')) then();
    else head();
  }

  function onDraft(p) {
    if (!EDITS.has(p.name)) return;
    let d = drafts.get(p.index);
    if (!d) drafts.set(p.index, d = { name: p.name, raw: '', step: null, waiting: false });
    d.raw += p.args;
    d.args = partialArgs(d.raw);
    latest = d;
    const path = clean(d.args.path);
    if (!path) return;
    if (path !== d.path) {
      d.path = path;
      reveal(path);
      if (d.name === 'edit_file' && !cache.has(path)) {
        cache.set(path, null);
        invoke('workshop_read', { path }).then(f => {
          cache.set(path, f && !f.binary ? f.text : '');
          if (latest === d && follows()) drawDraft(d);
        }, () => cache.set(path, ''));
      }
    }
    if (live !== path) setLive(path);
    if (follows()) drawDraft(d);
  }

  // the pinned file read again: changed under the editor unless it is what it started from, or what is being saved
  async function check(path) {
    if (!pinned || path !== shown.path) return;
    let f = null;
    try { f = await invoke('workshop_read', { path }); } catch { /* gone or unreadable: changed */ }
    if (!pinned || path !== shown.path) return;
    if (f?.text !== pinnedText && f?.text !== saving) { stale = true; head(); }
  }

  function onShop(e) {
    if (['wrote', 'edited', 'deleted'].includes(e.type)) check(e.path);
    if (e.type === 'files' && e.changed.some(c => c.path === shown.path)) check(shown.path);
    switch (e.type) {
      case 'saved': savedAt = e.at; drawNote(); return head();
      case 'files': {
        const fresh = e.changed.filter(c => !changed.has(c.path));
        changed = new Map(e.changed.map(c => [c.path, c]));
        for (const c of e.changed) cache.delete(c.path);
        drawNote();
        head();
        for (const c of fresh) reveal(c.path);
        return;
      }
      case 'opened': if (follows()) openFile(e.path, e.from); return;
      case 'wrote': return settle(e.path, () => showFile(e.path, e.text));
      case 'edited': return settle(e.path, () => openFile(e.path, e.line));
      case 'deleted': {
        const up = e.path.split('/').slice(0, -1).join('/');
        if (!up || nodes.get(up)?.open) list(up);
        return;
      }
      case 'ended': drafts.clear(); setLive(null); if (current) { const p = current.path; current = null; openFile(p); } return;
    }
  }

  function pick(path) {
    if (pinned && edited() !== pinnedText) { said.textContent = DIRTY; return; }
    if (pinned) unpin();
    current = null;
    if (changed.has(path)) openDiff(path); else openFile(path);
  }

  function unpin() {
    pinned = false;
    ta.remove();
    code.hidden = false;
    if (stale) openFile(shown.path); else showFile(shown.path, shown.text);
    stale = false;
  }
  pin.addEventListener('click', () => {
    if (pinned) return unpin();
    if (shown.kind !== 'file' || current) return;
    pinned = true;
    stale = false;
    pinnedText = shown.text;
    ta.value = shown.text;
    ta.setAttribute('aria-label', `Edit ${shown.path}`);
    said.textContent = '';
    code.hidden = true;
    code.after(ta);
    head();
    ta.focus();
  });
  ta.addEventListener('keydown', async e => {
    if (e.key === 'Escape') { e.preventDefault(); unpin(); return pin.focus(); }
    if (!((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's')) return;
    e.preventDefault();
    if (stale) { said.textContent = STALE; return; }
    const { path } = shown, text = edited();
    saving = text;
    try { await invoke('workshop_save', { path, text, base: await sha(pinnedText) }); } catch (err) {
      said.textContent = String(err);
      if (String(err) === STALE) { stale = true; head(); }
      return;
    } finally { saving = null; }
    pinnedText = text;
    if (shown.path === path) shown.text = text;
    said.textContent = '';
    // a command may write between the backend's check and its write: read it back to know
    let f = null;
    try { f = await invoke('workshop_read', { path }); } catch { /* gone or unreadable: changed */ }
    if (pinned && shown.path === path && pinnedText === text && f?.text !== text) { stale = true; head(); }
  });
  follow.addEventListener('click', () => { following = !following; head(); });
  difft.addEventListener('click', () => (shown.kind === 'diff' ? openFile(shown.path) : openDiff(shown.path)));

  return {
    // the pinned editor holds words not saved yet
    unsaved() { return pinned && pinnedText != null && edited() !== pinnedText; },
    onPiece(p) {
      switch (p.kind) {
        case 'CallDraft': return onDraft(p);
        // a new model turn numbers its calls from 0 again
        case 'Turn':
          drafts.clear();
          if (current) { const path = current.path; current = null; setLive(null); openFile(path); }
          return;
        case 'Step':
          for (const d of drafts.values()) {
            if (d.step || !d.args?.path || ![`Writing ${d.args.path}`, `Editing ${d.args.path}`].includes(p.text)) continue;
            d.step = p.id;
            if (follows()) drawDraft(d);
            return;
          }
          return;
        case 'Approve': {
          const d = byStep(p.id);
          if (!d) return;
          d.waiting = true;
          if (current === d) drawDraft(d);
          return;
        }
        case 'StepFailed': {
          const d = byStep(p.id);
          if (!d) return;
          forget(d);
          if (current === d) { current = null; openFile(d.path); }
          return;
        }
        case 'Shop': return onShop(p.e);
      }
    },
    load(v) {
      seq++;
      crew = (v.job?.model || v.who) ? nameOf(v.job?.model || v.who) : '';
      changed = new Map((v.changed ?? []).map(c => [c.path, c]));
      savedAt = null;
      live = null;
      drafts.clear();
      cache.clear();
      current = null;
      pinned = false;
      ta.remove();
      code.hidden = false;
      shown = { kind: 'none' };
      code.replaceChildren();
      said.textContent = 'Pick a file to see it here.';
      nodes.clear();
      box.replaceChildren();
      drawNote();
      head();
      return list('').then(() => Promise.all([...changed.keys()].map(reveal)));
    },
    /* a file's changes since the job's snapshot (the Undo dialog's See) */
    diff(path) { return openDiff(path); },
  };
}
