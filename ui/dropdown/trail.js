// The trail: a turn's steps in the conversation, one tile each on a thread, headed by the
// crew member doing them; when the turn ends it folds into one line. Step, thought and
// failure text comes from the models and the computer: text only.
import { ic } from './look/icons.js';
import { wing } from './look/wing.js';
import { crewOf } from './look/crew.js';
import { short, el } from './now.js';

const ICON = { read: 'scan', load: 'cpu', wake: 'cpu', think: 'bulb', write: 'pen', listen: 'ear', draw: 'brush', doc: 'doc', globe: 'globe', monitor: 'monitor', compass: 'compass', eye: 'eye', check: 'check',
  // the workshop's tools
  folder: 'folder', fcode: 'fcode', search: 'search', pen: 'pen', trash: 'trash', term: 'term', branch: 'branch', commit: 'commit', shield: 'shield' };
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
  compass: n => `did ${n} ${n === 1 ? 'thing' : 'things'} in the browser`,
};
// the person's one approval switch, as wilco-core's Approvals::label says it (a Rust test keeps them the same)
export const APPROVALS = { risky: 'Ask for risky', all: 'Approve all' };
// how a card reads the switch and flips it, set once by the panel: `now()` and `flip()` give the setting
let sw = null;
export function useSwitch(s) { sw = s; }
// Enter this soon after the approval got the focus, or after another key, was meant for something else
export const ARM = 500;
/** A click on `b` counts only when its press began on it ARM ms after `since()` (when its box appeared
 *  or last moved), never one that landed as it came up under the pointer; a key press (detail 0) needs
 *  the same wait. `onDown()` runs at the press, before the time is taken. Returns the check for a click. */
export function pressed(b, since, onDown = () => {}) {
  let down = 0;
  b.addEventListener('pointerdown', () => { onDown(); down = Date.now(); });
  return e => {
    const at = e.detail === 0 ? Date.now() : down;
    down = 0;
    return at > 0 && at - since() >= ARM;
  };
}
// a waiting approval is told to a screen reader here (the page's polite line); the keys never move to it
const heard = text => { const h = document.getElementById('asking'); if (h) h.textContent = text; };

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
    time.textContent = s.fail ? '' : running(s) ? (s.kind === 'load' && s.pct != null ? `${s.pct}%` : secs((t.paused || Date.now()) - s.t0)) : secs(s.t1 - s.t0);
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
    for (const a of s.asked || []) li.append(askBox(a));
    if (s.ask) li.append(askBox(s.ask));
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
  function askBox(a) {
    const s = a.s, box = el('div', live(a) && a.always ? 'approve always' : 'approve');
    const what = el('p', 'what', a.what);
    what.title = a.what;   // the whole of it, when the line is cut
    box.append(what);
    if (a.typed != null) box.append(el('p', 'typed', a.typed));
    if (a.note) box.append(el('p', 'note', a.note));
    if (a.rule) box.append(el('p', 'rule', a.rule));
    if (typeof a.picture === 'string' && a.picture.startsWith('data:image/png;base64,')) {
      const img = el('img');
      img.alt = '';
      img.src = a.picture;
      box.append(img);
    }
    if (!live(a)) return box;
    // an always-ask card says its own yes ("Send it") and never takes Enter: a click, or Tab then Enter on it
    const yes = button('check', a.yes, a.always ? '' : 'Enter'), no = button('close', 'Not this', 'Esc', 'q'), acts = el('div', 'fix');
    a.box = box;
    const okYes = pressed(yes, () => Math.max(a.shown, a.moved), () => moved(a));
    yes.addEventListener('click', e => {
      if (okYes(e)) return say(a, true);
      // too soon after it came or moved: the press is not a yes, and the box says so
      if (!box.querySelector('.again')) acts.append(el('span', 'again', 'Click again'));
    });
    no.addEventListener('click', () => say(a, false));
    // Enter says yes only on this approval itself, focused and laid out (not hidden), and only
    // once it has had the focus a while with no other key in between
    box.tabIndex = -1;
    box.addEventListener('focus', () => { a.at = Date.now(); });
    box.addEventListener('keydown', e => {
      if (e.key !== 'Enter') { a.at = Date.now(); return; }
      if (a.always || e.target !== box || e.repeat || Date.now() - a.at < ARM || !box.getClientRects().length) return;
      e.preventDefault();
      say(a, true);
    });
    acts.append(yes, no);
    // the one switch for all of Wilco, a tap away on a card it can spare (not an always card, nor
    // one for an app outside Wilco, on the person's own screen or for the internet, which ask
    // whatever it says): it counts from the next step
    if (sw && !a.always && !['outside', 'screen', 'network'].includes(a.group)) {
      const chip = el('button', 'chip-sw');
      chip.type = 'button';
      const show = v => {
        chip.textContent = APPROVALS[v] ?? APPROVALS.risky;
        chip.setAttribute('aria-pressed', String(v === 'all'));
      };
      sw.now().then(show, () => {});
      chip.addEventListener('click', () => sw.flip().then(show, () => {}));
      acts.append(chip);
    }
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
    if (t.said && !live(t.asked)) { t.said = false; heard(''); }
    if (refocus) t.asking()?.focus();
  }

  // the running step's own time, counted only while it runs
  t.stopClock = () => { clearInterval(t.clock); t.clock = 0; if (ticking === t) ticking = null; };
  /** The running steps' time stops (a yes waits) and goes on from there on resume. */
  t.pause = () => { if (t.paused || t.done) return; t.stopClock(); t.paused = Date.now(); };
  t.resume = () => {
    if (!t.paused) return;
    const d = Date.now() - t.paused;
    t.paused = 0;
    for (const s of t.steps.filter(running)) s.t0 += d;
    if (!t.done) clock();
  };
  function clock() {
    if (t.clock || t.done || t.paused) return;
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
  /** Step `key` ended with `fix` {label, icon, act} to press (a saved PDF to read); pressed once, it goes. */
  t.offer = (key, fix) => {
    const s = t.steps.find(x => x.key === key);
    if (!s) return;
    s.fix = { ...fix, act: b => { s.fix = null; paint(); fix.act(b); } };
    paint();
  };
  /** Card `key` waits for the person: `answer(true|false)` once; a newer approval makes this one inert.
   *  A card asked in the middle of a step (`<step>.<k>`) sits on that step, which runs on. */
  t.approve = (key, { what, typed, note, rule, picture, group, yes }, answer, crew = 'Wilco') => {
    if (t.done) return;
    const of = t.steps.find(x => x.key === key) || t.steps.find(x => running(x) && key.startsWith(`${x.key}.`));
    if (!of) t.step('monitor', { key, text: what });
    const s = of || t.steps.find(x => x.key === key);
    const always = group === 'always', label = typeof yes === 'string' && yes ? yes : 'Do it';
    // a card answered before the step ran stays in view above one that comes while it runs
    if (s.ask?.done) (s.asked ||= []).push(s.ask);
    s.ask = t.asked = { id: key, what, typed, note, rule, picture, group, always, yes: label, answer, s, at: Date.now(), shown: Date.now(), moved: 0 };
    watching = () => moved(t.asked);
    paint();
    // in view, but the keys stay where they are: Enter answers only once the person moved to it (click or Tab)
    t.asking()?.scrollIntoView({ block: 'nearest' });
    t.said = true;
    heard(`${crew} asks: ${what}. ${label} or Not this is in the panel.`);
  };
  /** Step `key`'s approval was answered (anywhere): it no longer asks. */
  t.answered = key => {
    const a = t.asked;
    if (!a || a.done || a.id !== key) return;
    a.done = true;
    paint();
  };
  /** The approval waiting now, if any (its box). */
  t.asking = () => ol.querySelector('.approve[tabindex]');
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
  /** The model is asked again: the thought it showed goes. */
  t.unthink = () => {
    const s = t.steps.find(x => x.kind === 'think');
    if (!s || t.done) return;
    s.thought = '';
    const span = ol.querySelector('.st[data-kind="think"] .thought span:not(.caret)');
    if (span) span.textContent = '';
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
