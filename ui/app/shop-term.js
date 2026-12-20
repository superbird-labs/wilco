// The Workshop's terminal (s16 A, B): each command with who ran it and how it ended, its
// output with colours, and the person's own line at the bottom. Commands and output are
// untrusted: they only ever become text nodes. Output is kept to a head and a tail per
// command, and the whole view to a bound, so a flood cannot take the page.
import { icl } from './icons.js';
import { tip } from '../look/icons.js';
import { nameOf } from './crew.js';

// per command on screen: the first and the last 100 KB
const HEAD = 100 << 10, TAIL = 100 << 10;
// the whole view: the oldest commands go past this
const ALL = 1 << 20;
const SLICE = 4 << 10;
const INTERACTIVE = new Set(['vi', 'vim', 'nvim', 'nano', 'emacs', 'less', 'more', 'top', 'htop', 'man', 'watch']);
const NO_TTY = 'The workshop terminal does not run interactive programs.';
const LEFT_OUT = n => `${n} KB left out here; the whole log is kept in Sessions.`;
const NET_OFF = 'In the sandbox, no internet';
const NET_ON = 'In the sandbox, internet on for this job';

const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); e.append(...kids); return e; };
const secs = ms => `${(ms / 1000).toFixed(1)} s`;

// an escape sequence cut off at the end of a piece waits for the rest
const HOLD = /\x1b(?:\[[0-?]*[ -/]*|\][^\x07\x1b]*\x1b?|[ -/]*)?$/;
const TOK = /\x1b\[([0-?]*)[ -/]*([@-~])|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]?|\r\n|\n|\r|[\x00-\x08\x0b\x0c\x0e-\x1a\x1c-\x1f\x7f]+|[^\x00-\x08\x0a-\x1f\x7f]+/g;

/* Terminal text as nodes: SGR colours (30–37, 90–97, 38;5;n under 16) and bold become
   span classes, every other escape goes, a lone \r rewrites the current line. Text in one
   colour is one node, newlines and all. `state` carries the colours, the current line's
   nodes (each with where the line starts in it) and a cut-off escape to the next piece;
   `wiped` lists [parent, chars] taken from nodes of earlier pieces, so their counts can follow. */
export function ansi(text, state = {}) {
  const st = { fg: state.fg ?? null, bold: !!state.bold, line: state.line ?? [], rest: '', cr: false, wiped: [] };
  const frag = document.createDocumentFragment();
  let s = (state.rest ?? '') + String(text);
  const hold = HOLD.exec(s);
  if (hold && hold[0].length < 256) { st.rest = s.slice(hold.index); s = s.slice(0, hold.index); }
  // text not yet made a node, and where the current line starts in it
  let buf = '', from = 0;
  const flush = () => {
    if (!buf) return;
    let n;
    if (st.fg !== null || st.bold) {
      n = el('span', { textContent: buf });
      if (st.fg !== null) n.classList.add(`a${st.fg}`);
      if (st.bold) n.classList.add('ab');
    } else n = document.createTextNode(buf);
    frag.append(n);
    if (from < buf.length) st.line.push({ n, from });
    buf = '';
    from = 0;
  };
  const wipe = () => {
    for (const { n, from: f } of st.line) {
      const was = n.textContent.length, at = n.parentNode;
      if (f) n.textContent = n.textContent.slice(0, f); else n.remove();
      if (at !== frag) st.wiped.push([at, f ? was - f : was]);
    }
    st.line = [];
    buf = buf.slice(0, from);
  };
  if (state.cr && s) { if (s[0] !== '\n') wipe(); } else if (state.cr) st.cr = true;
  const sgr = ps => {
    const a = ps === '' ? [0] : ps.split(/[;:]/).map(Number);
    for (let i = 0; i < a.length; i++) {
      const c = a[i];
      if (c === 0) { st.fg = null; st.bold = false; } else if (c === 1) st.bold = true;
      else if (c === 22) st.bold = false;
      else if (c >= 30 && c <= 37) st.fg = c - 30;
      else if (c === 39) st.fg = null;
      else if (c >= 90 && c <= 97) st.fg = c - 82;
      else if (c === 38 || c === 48) {
        // shortcut: 256-colour codes past 16 and true colour show in the default colour
        if (a[i + 1] === 5) { if (c === 38) st.fg = a[i + 2] < 16 ? a[i + 2] : null; i += 2; } else if (a[i + 1] === 2) i += 4;
      }
    }
  };
  for (const m of s.matchAll(TOK)) {
    const t = m[0];
    if (t[0] === '\x1b') { if (m[2] === 'm' && !/[<=>?]/.test(m[1])) { flush(); sgr(m[1]); } continue; }
    if (t === '\n' || t === '\r\n') { buf += '\n'; from = buf.length; st.line = []; continue; }
    if (t === '\r') { if (m.index + 1 === s.length) st.cr = true; else wipe(); continue; }
    if (t.charCodeAt(0) < 32 && t[0] !== '\t' || t[0] === '\x7f') continue;
    buf += t;
  }
  flush();
  return { frag, state: st };
}

/* The first word of each part of a command line, past VAR=value. */
const programs = line => line.split(/[;&|()]+/).map(p => p.trim().split(/\s+/).find(w => !/^\w+=/.test(w)) ?? '').map(w => w.split('/').pop());

export function setupTerm({ box, invoke, project = () => null }) {
  const netEl = el('span');
  const clear = el('button', { type: 'button', className: 'hb' }, icl('trash'));
  tip(clear, 'Clear the terminal', '', 'under end');
  const out = el('div', { className: 'tout' });
  out.setAttribute('role', 'log');
  out.setAttribute('aria-label', 'Terminal output');
  // a flood of output is not read out line by line
  out.setAttribute('aria-live', 'off');
  const said = el('p', { className: 'said' });
  said.setAttribute('aria-live', 'polite');
  const input = el('input', { type: 'text', placeholder: 'Type a command, it runs here in the sandbox', spellcheck: false, autocomplete: 'off' });
  input.setAttribute('aria-label', 'Your command');
  box.replaceChildren(
    el('div', { className: 'ph' }, icl('term'), el('b', { textContent: 'Terminal' }), netEl, el('span', { className: 'grow' }), clear),
    out, said, el('label', { className: 'tin' }, el('span', { className: 'p', textContent: 'you $' }), input));

  let model = '';
  // the command block being written to, per who ran it; the one waiting for a yes
  let open = {}, wait = null, size = 0;
  const blocks = [];

  const atEnd = () => out.scrollTop + out.clientHeight >= out.scrollHeight - 24;
  function write(f) {
    const end = atEnd();
    f();
    // the oldest commands go once the view holds too much
    while (size > ALL && blocks.length > 1) { const b = blocks.shift(); size -= b.headN + b.tailN; b.el.remove(); }
    if (end) out.scrollTop = out.scrollHeight;
  }

  function block(who, command) {
    const b = { headN: 0, tailN: 0, head: el('div', { className: 'o' }), tail: null, gone: 0, kept: [], st: {} };
    b.el = el('div', { className: 'tblk' });
    if (command !== undefined) {
      b.ex = el('span', { className: 'ex' });
      b.cmd = el('span', { className: 'c', textContent: command });
      b.line = el('div', { className: 'cmd' }, el('span', { className: 'p', textContent: `${who === 'you' ? 'you' : model || 'crew'} $ ` }), b.cmd, b.ex);
      b.el.append(b.line);
    }
    b.el.append(b.head);
    blocks.push(b);
    out.append(b.el);
    return b;
  }
  const status = (b, text, live) => { b.ex.textContent = text; b.line.classList.toggle('wait', !!live); };

  // in slices, so the head stops at its size and the tail drops small pieces
  function add(b, text) {
    for (let i = 0; i < text.length;) {
      let k = Math.min(text.length, i + (!b.tail && b.headN < HEAD ? HEAD - b.headN : SLICE));
      if (k < text.length && k - 1 > i && /[\ud800-\udbff]/.test(text[k - 1])) k--;
      piece(b, text.slice(i, k));
      i = k;
    }
  }
  function piece(b, text) {
    const r = ansi(text, b.st);
    b.st = r.state;
    // a \r took text off nodes already shown: the counts lose it too
    for (const [at, k] of r.state.wiped) {
      if (at === b.head) b.headN -= k; else b.tailN -= k;
      size -= k;
    }
    const n = r.frag.textContent.length;
    size += n;
    if (!b.tail && b.headN < HEAD) { b.head.append(r.frag); b.headN += n; return; }
    // past the head: the newest 100 KB, with the line saying how much fell out between
    if (!b.tail) {
      b.cut = el('div', { className: 'cut' });
      b.tail = el('div', { className: 'o' });
      b.el.append(b.cut, b.tail);
    }
    b.kept.push(...r.frag.childNodes);
    b.tail.append(r.frag);
    b.tailN += n;
    while (b.tailN > TAIL && b.kept.length) {
      const x = b.kept.shift(), len = x.isConnected ? x.textContent.length : 0;
      x.remove();
      // a node gone from the screen is no longer part of the line a \r rewrites
      const i = b.st.line.findIndex(l => l.n === x);
      if (i >= 0) b.st.line.splice(i, 1);
      b.tailN -= len;
      b.gone += len;
      size -= len;
    }
    if (b.gone) b.cut.textContent = LEFT_OUT(Math.ceil(b.gone / 1024));
  }

  function onShop(e) {
    switch (e.type) {
      case 'waiting': return write(() => {
        wait = block('model', e.command);
        status(wait, 'waiting for your yes', true);
      });
      case 'cmd_start': return write(() => {
        let b;
        if (e.who === 'model' && wait) { b = wait; b.cmd.textContent = e.command; wait = null; } else b = block(e.who, e.command);
        open[e.who] = b;
        status(b, 'running');
      });
      case 'out': return write(() => add(open[e.who] ?? (open[e.who] = block(e.who)), e.text));
      case 'cmd_end': {
        const b = open[e.who];
        delete open[e.who];
        if (!b?.ex) return;
        return status(b, e.exit != null ? `exit ${e.exit} after ${secs(e.ms)}` : e.why === 'Stopped' || !e.why ? 'stopped' : e.why);
      }
      case 'ended': return notRun();
    }
  }
  function notRun() { if (wait) { status(wait, 'not run'); wait = null; } }

  function reset() { out.replaceChildren(); blocks.length = 0; size = 0; open = {}; wait = null; }
  clear.addEventListener('click', reset);

  input.addEventListener('keydown', async e => {
    if (e.key === 'c' && e.ctrlKey && input.selectionStart === input.selectionEnd) {
      e.preventDefault();
      said.textContent = '';
      try { await invoke('workshop_shell_break', { project: project() }); } catch (err) { said.textContent = String(err); }
      return;
    }
    if (e.key !== 'Enter') return;
    const command = input.value;
    if (!command.trim()) return;
    if (programs(command).some(p => INTERACTIVE.has(p))) { said.textContent = NO_TTY; return; }
    said.textContent = '';
    try { await invoke('workshop_shell', { project: project(), command }); } catch (err) { said.textContent = String(err); return; }
    if (input.value === command) input.value = '';
  });

  return {
    onPiece(p) {
      if (p.kind === 'Shop') return onShop(p.e);
      // a run that waited and got a no never starts
      if (p.kind === 'StepFailed') notRun();
    },
    /* the project's kept terminal on opening it; a wait no longer awaited did not run */
    load(events, { who, waiting } = {}) {
      model = who ? nameOf(who).toLowerCase() : '';
      reset();
      said.textContent = '';
      for (const e of events ?? []) onShop(e);
      if (!waiting) notRun();
      out.scrollTop = out.scrollHeight;
    },
    net(on) { netEl.textContent = on ? NET_ON : NET_OFF; },
    say(text) { said.textContent = text ? String(text) : ''; },
  };
}
