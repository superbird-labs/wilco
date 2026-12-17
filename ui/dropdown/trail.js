// The trail: a turn's steps in the conversation, one tile each on a thread, headed by the
// crew member doing them; when the turn ends it folds into one line. Step, thought and
// failure text comes from the models and the computer: text only.
import { ic } from './look/icons.js';
import { wing } from './look/wing.js';
import { crewOf } from './look/crew.js';
import { short, el } from './now.js';

const ICON = { read: 'scan', load: 'cpu', wake: 'cpu', think: 'bulb', write: 'pen', listen: 'ear', draw: 'brush' };
// what each step says while it runs, and once done; `name` is the emphasised word
const SAYS = {
  read: () => ['Read your question'],
  load: n => [['Loading ', 'Loaded '], n, ' into the graphics card'],
  think: () => ['Thinking it through'],
  write: () => [['Writing the answer', 'Wrote the answer']],
  listen: n => [['Listening to ', 'Listened to '], n],
};
// how a finished step reads in the folded line
const DID = { load: 'loaded', wake: 'woke the engine', write: 'wrote', listen: 'listened', draw: 'drew' };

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
/** A fresh trail in `ol`, folding into `pill` when it ends. */
export function makeTrail(ol, pill) {
  if (ticking) ticking.stopClock();
  const t = { steps: [], t0: Date.now(), done: false, clock: 0 };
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
    if (s.fix) {
      const fix = el('div', 'fix'), b = el('button', 'btn');
      b.type = 'button';
      b.dataset.unload = s.fix.id;
      b.append(ic('power'), `Unload ${s.fix.name} and go on`);
      fix.append(b);
      li.append(fix);
    }
    return li;
  }
  const paint = () => ol.replaceChildren(...t.steps.map(row));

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
    if (error) return;
    const did = t.steps.map(s => (s.kind === 'think' ? `thought ${whole(s.t1 - s.t0)} s` : DID[s.kind])).filter(Boolean);
    const tile = el('span', 'tile');
    tile.append(ic('check'));
    pill.replaceChildren(tile, el('span', null, `Worked ${whole(end - t.t0)} s${did.length ? `: ${did.join(', ')}` : ''}`), ic('chev', 'down'));
    pill.setAttribute('aria-expanded', 'false');
    pill.hidden = false;
    ol.hidden = true;
  };
  return t;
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
