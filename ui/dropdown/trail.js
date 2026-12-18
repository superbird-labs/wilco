// The trail: a turn's steps in the conversation, one tile each on a thread, headed by the
// crew member doing them; when the turn ends it folds into one line. Step, thought and
// failure text comes from the models and the computer: text only.
import { ic } from './look/icons.js';
import { wing } from './look/wing.js';
import { crewOf } from './look/crew.js';
import { short, el } from './now.js';

const ICON = { read: 'scan', load: 'cpu', wake: 'cpu', think: 'bulb', write: 'pen', listen: 'ear', draw: 'brush', doc: 'doc', globe: 'globe', monitor: 'monitor', eye: 'eye', check: 'check' };
// what each step says while it runs, and once done; `name` is the emphasised word
const SAYS = {
  read: () => ['Read your question'],
  load: n => [['Loading ', 'Loaded '], n, ' into the graphics card'],
  think: () => ['Thinking it through'],
  write: () => [['Writing the answer', 'Wrote the answer']],
  listen: n => [['Listening to ', 'Listened to '], n],
};
// how a finished step reads in the folded line
// how a finished step reads in the folded line; a tool's steps are counted into one entry
const DID = {
  load: 'loaded', wake: 'woke the engine', write: 'wrote', listen: 'listened', draw: 'drew',
  doc: n => (n === 1 ? 'read 1 document' : `read ${n} documents`),
  globe: n => (n === 1 ? 'read a page' : `read ${n} pages`),
  monitor: n => `did ${n} ${n === 1 ? 'thing' : 'things'} on the computer`,
};
/** What a page fetch tells the person, each time before Wilco goes to the internet. */
export const CONSENT = "Wilco will go to the internet once to get this page. The site sees this computer's address. Nothing you wrote here is sent.";
// Enter this soon after the approval got the focus, or after another key, was meant for something else
const ARM = 500;
// a field holding words keeps the focus: the person is typing there
const typing = () => { const f = document.activeElement; return !!f?.matches?.('textarea, input') && !!f.value; };

// thoughts can run to many thousands of words: only the newest part is kept, so each piece stays cheap
const THOUGHT = 2000;
const secs = ms => `${(ms / 1000).toFixed(1)} s`;
const whole = ms => (ms < 500 ? '<1' : String(Math.round(ms / 1000)));

/** Head a turn with who does it: the crew's small face, name and first line; else the wing and the short id. */
export function speaker(who, id, fallback = '') {
  const c = crewOf(id), face = who.querySelector('.face');
  face.hidden = !c.small;
  if (c.small) face.src = c.small;
  who.querySelector('.disc').hidden = !!c.small;
  who.querySelector('.name').textContent = c.name || (id ? short(id) : fallback);
  who.querySelector('.line').textContent = c.line.split('.')[0];
  who.hidden = false;
}
/** The parts a speaker line needs, built once into an empty `.who`. */
export function setupSpeaker(who) {
  const face = el('img', 'face'), disc = el('span', 'disc');
  face.alt = '';
  face.hidden = true;
  disc.append(wing());
  who.replaceChildren(face, disc, el('b', 'name'), el('span', 'line'));
  who.hidden = true;
}

let ticking = null;          // the trail whose running step's clock is counting
// the waiting approval's moves are noted as they happen (a scroll, a resize), so a click a while
// after the sheet scrolled counts; one that lands just as it moved does not
let watching = null;
addEventListener('scroll', () => watching?.(), true);
addEventListener('resize', () => watching?.());
/** A fresh trail in `ol`, folding into `pill` when it ends; with `records` (a saved
 *  sheet's `steps`: {tool, text, ms, failed}) it is that finished trail, folded. */
export function makeTrail(ol, pill, records = null) {
  if (ticking && !records) ticking.stopClock();
  const t = { steps: [], t0: Date.now(), done: false, clock: 0, asked: null, keep: false };
  ol.replaceChildren();
  ol.hidden = false;
  pill.hidden = true;
  const running = s => !s.t1 && !t.done;

  function text(s) {
    const span = el('span', 't');
    if (s.fail) { span.textContent = s.fail; return span; }
    // a step given its own words says them (and `doneText` once done); the others say their kind's
    const says = s.text != null ? [[s.text, s.doneText ?? s.text]] : SAYS[s.kind](s.name);
    says.forEach((p, i) => {
      if (Array.isArray(p)) span.append(p[running(s) ? 0 : 1]);
      else if (i === 1 && s.text == null) span.append(el('em', null, p || ''));
      else span.append(p);
    });
    return span;
  }
  function row(s) {
    const li = el('li', running(s) ? 'st now' : s.fail ? 'st fail' : 'st'), tile = el('span', 'tile');
    li.dataset.kind = s.kind;
    if (s.title) li.title = s.title;
    tile.dataset.i = s.fail ? 'x' : ICON[s.kind];
    tile.append(ic(tile.dataset.i));
    const t1 = text(s), time = el('time');
    time.textContent = s.fail ? '' : running(s) ? (s.kind === 'load' && s.pct != null ? `${s.pct}%` : secs(Date.now() - s.t0)) : secs(s.t1 - s.t0);
    li.append(tile, t1, time);
    if (s.thought != null) {
      // open while it thinks; afterwards a tap on the chevron opens it again
      const fold = el('button', 'fold'), thought = el('div', 'thought'), p = el('p'), words = el('span');
      fold.type = 'button';
      fold.setAttribute('aria-label', 'Show the thoughts');
      fold.setAttribute('aria-expanded', String(running(s)));
      fold.append(ic('chev', 'down'));
      t1.append(fold);
      words.textContent = s.thought;
      p.append(words);
      if (running(s)) p.append(el('span', 'caret'));
      thought.append(p);
      thought.hidden = !running(s);
      li.append(thought);
    }
    if (running(s) && s.pct != null) {
      const bar = el('div', 'bar'), i = el('i');
      i.style.setProperty('--p', String(s.pct / 100));
      bar.append(i);
      li.append(bar);
    }
    if (s.ask) li.append(askBox(s));
    if (s.fix) {
      const fix = el('div', 'fix'), b = button(s.fix.icon, s.fix.label);
      b.addEventListener('click', () => s.fix.act(b));
      fix.append(b);
      li.append(fix);
    }
    return li;
  }
  // only the newest approval, on a step still running and never answered, can be answered
  const live = a => t.asked === a && !a.done && running(a.s);
  function say(a, yes) {
    if (!live(a)) return;
    a.done = true;
    paint();
    a.answer(yes);
  }
  // what is asked: model and computer words as text, the typed text in full, the picture only as a PNG data URL
  function askBox(s) {
    const a = s.ask, box = el('div', 'approve');
    const what = el('p', 'what', a.what);
    what.title = a.what;   // the whole of it, when the line is cut
    box.append(what);
    if (a.typed != null) box.append(el('p', 'typed', a.typed));
    if (a.note) box.append(el('p', 'note', a.note));
    // a link the model wants opened is a page fetch like any other: the same words before the yes
    if (s.kind === 'globe') box.append(el('p', 'note', CONSENT));
    if (typeof a.picture === 'string' && a.picture.startsWith('data:image/png;base64,')) {
      const img = el('img');
      img.alt = '';
      img.src = a.picture;
      box.append(img);
    }
    if (!live(a)) return box;
    const yes = button('check', 'Do it', 'Enter'), no = button('close', 'Not this', 'Esc', 'q'), acts = el('div', 'fix');
    a.box = box;
    // a click counts only when its press began on the button ARM ms after the box appeared or last
    // moved (never one that landed as it came up under the pointer); a key press (detail 0) needs the same wait
    const pressed = b => {
      let down = 0;
      b.addEventListener('pointerdown', () => { moved(a); down = Date.now(); });
      return e => {
        const at = e.detail === 0 ? Date.now() : down;
        down = 0;
        return at > 0 && at - Math.max(a.shown, a.moved) >= ARM;
      };
    };
    const okYes = pressed(yes);
    yes.addEventListener('click', e => { if (okYes(e)) say(a, true); });
    no.addEventListener('click', () => say(a, false));
    // Enter says yes only on this approval itself, focused and laid out (not hidden), and only
    // once it has had the focus a while with no other key in between
    box.tabIndex = -1;
    box.addEventListener('focus', () => { a.at = Date.now(); });
    box.addEventListener('keydown', e => {
      if (e.key !== 'Enter') { a.at = Date.now(); return; }
      if (e.target !== box || e.repeat || Date.now() - a.at < ARM || !box.getClientRects().length) return;
      e.preventDefault();
      say(a, true);
    });
    acts.append(yes, no);
    box.append(acts);
    return box;
  }
  // where the live approval sits on screen; a change counts as a new appearance
  function moved(a) {
    if (!a?.box?.isConnected) return;
    const r = a.box.getBoundingClientRect();
    if (r.top !== a.top || r.left !== a.left) Object.assign(a, { top: r.top, left: r.left, moved: Date.now() });
  }
  function paint() {
    const refocus = ol.contains(document.activeElement) && document.activeElement.matches('.approve');
    ol.replaceChildren(...t.steps.map(row));
    moved(t.asked);
    if (refocus) t.asking()?.focus();
  }

  // the running step's own time, counted only while it runs
  t.stopClock = () => { clearInterval(t.clock); t.clock = 0; if (ticking === t) ticking = null; };
  function clock() {
    if (t.clock || t.done) return;
    ticking = t;
    t.clock = setInterval(() => {
      const s = t.steps.find(running), time = ol.querySelector('.st.now time');
      if (s && time && !(s.kind === 'load' && s.pct != null)) time.textContent = secs(Date.now() - s.t0);
    }, 100);
  }

  /** Step `key` (default its kind) runs now; the others still running are done. */
  t.step = (kind, opts = {}) => {
    if (t.done) return;
    const now = Date.now(), key = opts.key || kind;
    let s = t.steps.find(x => x.key === key);
    if (s && (s.t1 || (s.text === opts.text && s.pct === opts.pct && s.name === opts.name))) return;
    for (const o of t.steps) if (!o.t1 && o.key !== key) o.t1 = now;
    if (!s) t.steps.push(s = { key, kind, t0: now });
    Object.assign(s, opts);
    paint();
    clock();
  };
  /** Step `key` ended with nothing after it yet. */
  t.close = key => {
    const s = t.steps.find(x => x.key === key && !x.t1);
    if (s) { s.t1 = Date.now(); paint(); }
  };
  /** Step `key` failed with `text` (its own row when it never ran), with `fix` {label, icon, act} if any; the turn goes on. */
  t.fail = (key, text, fix = null) => {
    if (t.done) return;
    let s = t.steps.find(x => x.key === key);
    if (!s) t.steps.push(s = { key, kind: 'fail', t0: Date.now() });
    s.t1 ??= Date.now();
    Object.assign(s, { fail: text, fix });
    paint();
  };
  /** Step `key` waits for the person: `answer(true|false)` once; a newer approval makes this one inert. */
  t.approve = (key, { what, typed, note, picture }, answer) => {
    if (t.done) return;
    if (!t.steps.some(x => x.key === key)) t.step('monitor', { key, text: what });
    const s = t.steps.find(x => x.key === key);
    s.ask = t.asked = { what, typed, note, picture, answer, s, at: Date.now(), shown: Date.now(), moved: 0 };
    watching = () => moved(t.asked);
    paint();
    if (!typing()) t.asking()?.focus();
  };
  /** The approval waiting now, if any (its box). */
  t.asking = () => ol.querySelector('.approve[tabindex]');
  /** Gives the waiting approval the focus, armed afresh; false when none waits. */
  t.focusAsk = () => {
    const box = t.asking();
    if (!box) return false;
    t.asked.at = Date.now();
    box.focus();
    return true;
  };
  /** Esc: the approval waiting now says no; false when none waits. */
  t.no = () => {
    if (!t.asked || !live(t.asked)) return false;
    say(t.asked, false);
    return true;
  };
  /** The job was stopped: what was running says so, and the steps stay in view. */
  t.stop = () => {
    for (const s of t.steps.filter(running)) t.fail(s.key, 'Stopped');
    t.keep = true;
  };
  /** A piece of thought: the thinking step runs, and shows it as it comes. */
  t.think = words => {
    if (t.done) return;
    let s = t.steps.find(x => x.kind === 'think');
    if (s?.t1) return;       // a thought after the writing started: the step stays as it was
    if (!s) { t.step('think', { thought: '' }); s = t.steps.at(-1); }
    s.thought = (s.thought + (words || '')).slice(-THOUGHT);
    const span = ol.querySelector('.st[data-kind="think"] .thought span:not(.caret)');
    if (span) span.textContent = s.thought;
  };
  /** The turn ended: a failure stays in view as its own row after the steps (with `fix` if any), else it folds. */
  t.end = (error, fix = null) => {
    if (t.done) return;
    const end = Date.now();
    for (const s of t.steps) s.t1 ??= end;
    if (error) t.steps.push({ key: 'fail', kind: 'fail', t0: end, t1: end, fail: error, fix });
    t.done = true;
    t.stopClock();
    paint();
    // a fix still to press, or a stopped job, stays in view
    if (error || t.keep || t.steps.some(s => s.fix)) return;
    const ok = t.steps.filter(s => !s.fail), n = k => ok.filter(s => s.kind === k).length;
    const did = ok.map((s, i) => {
      if (s.kind === 'think') return `thought ${whole(s.t1 - s.t0)} s`;
      const d = DID[s.kind];
      return typeof d !== 'function' ? d : ok.findIndex(o => o.kind === s.kind) === i ? d(n(s.kind)) : null;
    }).filter(Boolean);
    const tile = el('span', 'tile');
    tile.append(ic('check'));
    pill.replaceChildren(tile, el('span', null, `Worked ${whole(end - t.t0)} s${did.length ? `: ${did.join(', ')}` : ''}`), ic('chev', 'down'));
    pill.setAttribute('aria-expanded', 'false');
    pill.hidden = false;
    ol.hidden = true;
  };
  if (records) {
    let at = t.t0 = Date.now() - records.reduce((sum, r) => sum + r.ms, 0);
    t.steps.push(...records.map((r, i) => ({ key: `r${i}`, kind: r.tool, text: r.text, t0: at, t1: (at += r.ms), ...(r.failed && { fail: r.text }) })));
    t.end(null);
  }
  return t;
}

/** A trail button: its icon, its label and, when it has one, its key. */
function button(icon, label, key = '', cls = '') {
  const b = el('button', ('btn ' + cls).trim());
  b.type = 'button';
  b.append(ic(icon), label, ...(key ? [el('kbd', null, key)] : []));
  return b;
}

/** Clicks on any trail on the sheet, the moved-up ones too: the folded line, a thought's chevron. */
export function onTrailClick(e) {
  const pill = e.target.closest('button.done');
  if (pill) {
    const ol = pill.parentElement.querySelector('.trail'), open = ol.hidden;
    ol.hidden = !open;
    pill.setAttribute('aria-expanded', String(open));
    return true;
  }
  const fold = e.target.closest('.st .fold');
  if (!fold) return false;
  const thought = fold.closest('.st').querySelector('.thought'), open = thought.hidden;
  thought.hidden = !open;
  fold.setAttribute('aria-expanded', String(open));
  return true;
}
