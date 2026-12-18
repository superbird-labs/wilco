// Talk out loud as a call: the crew member who answers, their face and name, the strands,
// what the call is doing in one line, and Mute, Hang up, Words. Words (on by default) is the
// dispatch tape: each turn a line as it is heard and said; off, the big face and strands.
// Hung up, the call leaves one card in the conversation and is kept turn by turn.
// The hands-free loop itself stays in app.js; this is the view, its controls and the tape.
import { ic } from './look/icons.js';
import { wing } from './look/wing.js';
import { crewOf } from './look/crew.js';
import { short } from './now.js';

const nameOf = id => crewOf(id).name || (id ? short(id) : 'Wilco');
const clock = ms => { const s = Math.max(0, Math.floor(ms / 1000)); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; };
const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; };
// a word is what has a letter or a digit in it, as the voice counts them
const WORD = /[\p{L}\p{N}]/u;
const counted = t => WORD.test(t);

// the index in `parts` just after its n-th word
const after = (parts, n) => { let c = 0, i = 0; for (; i < parts.length && c < n; i++) if (counted(parts[i])) c++; return i; };

/* one line of the tape: `parts` alternate words and the spaces between them; `k` words said */
function paint(p, parts, k, cut) {
  if (k == null) return p.replaceChildren(el('span', 'up', parts.join('')));
  const i = after(parts, k);
  if (cut) return p.replaceChildren(parts.slice(0, i).join(''), el('span', 'cutat'), el('span', 'cut', parts.slice(i).join('').trimStart()));
  if (k === Infinity) return p.replaceChildren(parts.join(''));
  // the word in the air is red, what is written and not said yet waits in faint ink
  const rest = parts.slice(i).join('');
  p.replaceChildren(...(i ? [parts.slice(0, i - 1).join(''), el('span', 'w', parts[i - 1])] : []), ...(rest ? [el('span', 'up', rest)] : []));
}

/** A line of the call (on the tape, or on the card): who, when, the words, and where it was cut. */
function lineEl(turn) {
  const ln = el('div', turn.who === 'you' ? 'ln you' : 'ln'), p = el('p');
  ln.append(el('time', '', clock(turn.at)), p);
  // a cut answer: what was said, the bar, and the unsaid rest as a ghost, as the tape showed it
  if (turn.said != null) p.replaceChildren(...(turn.shown ? turn.shown.cloneNode(true).childNodes : [turn.said, el('span', 'cutat')]));
  else p.textContent = turn.text;
  return ln;
}

// `tell`: the app is told who is on the call and whether it is muted (who null: no call), for the bar
export function setupCall(card, root, { mute, hangUp, reduce = false, tell = () => {} }) {
  const $ = s => root.querySelector(s);
  const face = $('.whois img'), disc = $('.whois .disc'), name = $('.whois .echo'), line = $('.whois .line'), now = $('.now'), note = $('.say'), time = $('.whois time'), tape = $('.tape');
  const muteBtn = $('#mute'), peekBtn = $('#peek');
  disc.append(wing());
  for (const [b, icon] of [[muteBtn, 'micoff'], [$('#hangup'), 'x'], [peekBtn, 'file']]) b.querySelector('.o').append(ic(icon));
  const press = (b, on) => b.setAttribute('aria-pressed', String(on));
  let t0 = 0, model = '', tick = 0, turns = [];
  const shown = new WeakMap();   // each turn's line as seen, for the card (never kept)
  const since = () => Date.now() - t0;
  const told = () => tell({ who: call.open ? name.textContent : null, muted: call.open && call.muted });

  muteBtn.addEventListener('click', () => {
    const on = muteBtn.getAttribute('aria-pressed') !== 'true';
    press(muteBtn, on);
    told();
    mute(on);
  });
  $('#hangup').addEventListener('click', () => hangUp());
  peekBtn.addEventListener('click', () => {
    const on = !card.hasAttribute('data-words');
    card.toggleAttribute('data-words', on);
    press(peekBtn, on);
    call.onview?.();
  });

  // a turn on the tape: `rec` is what is kept, the element what is seen
  function turn(who) {
    const rec = { who, text: '', at: since(), ms: 0 }, ln = el('div', who === 'you' ? 'ln you' : 'ln'), p = el('p');
    shown.set(rec, p);
    const stamp = el('time', '', clock(rec.at));
    ln.append(stamp, p);
    tape.append(ln);
    turns.push(rec);
    const begin = () => { rec.at = since(); stamp.textContent = clock(rec.at); };
    const over = () => { rec.ms = Math.max(0, since() - rec.at); };
    return { rec, ln, p, begin, over, drop() { ln.remove(); turns = turns.filter(t => t !== rec); } };
  }

  const call = {
    onview: null,
    get open() { return card.dataset.call === 'on'; },
    get muted() { return muteBtn.getAttribute('aria-pressed') === 'true'; },
    get words() { return card.hasAttribute('data-words'); },
    // the crew member on the line; one the person added gets the plain wing and a name from its id
    who(id) {
      const c = crewOf(id), n = nameOf(id);
      model = id || model;
      face.hidden = !c.small;
      if (c.small) face.src = c.small;
      disc.hidden = !!c.small;
      name.textContent = n;
      name.dataset.t = n;
      line.textContent = c.line.split('.')[0];
      if (call.open) told();
    },
    start(id) {
      call.who(id);
      press(muteBtn, false);
      press(peekBtn, true);
      card.setAttribute('data-words', '');
      tape.replaceChildren();
      note.textContent = '';
      turns = [];
      t0 = Date.now();
      time.textContent = clock(0);
      clearInterval(tick);
      tick = setInterval(() => { time.textContent = clock(since()); }, 1000);
      card.dataset.call = 'on';
      told();
    },
    /** Ends the view; the call as kept (null if none was open, no turns if nothing was said). */
    end() {
      if (!call.open) return null;
      clearInterval(tick);
      delete card.dataset.call;
      card.removeAttribute('data-words');
      told();
      const kept = turns.filter(t => t.text);
      // a cut line goes to the card as it was seen (the bar and the unsaid sentences); not kept
      const out = t => Object.defineProperty({ who: t.who, text: t.text, ...(t.said != null && { said: t.said }), at: t.at, ms: t.ms }, 'shown', { value: shown.get(t) });
      return { model, started: Math.floor(t0 / 1000), ms: since(), turns: kept.map(out) };
    },
    // `quiet`: a word for nothing live (Muted), in ink, not red
    say(word, quiet = false) {
      now.textContent = word;
      now.toggleAttribute('data-quiet', quiet);
    },
    note(text = '') { note.textContent = text; },

    /** The person's turn, live: a red caret until the words land, newest word red as they do. */
    you() {
      const t = turn('you'), caret = el('span', 'caret');
      t.p.append(caret);
      let spoke = false, reveal = 0;
      return {
        // the first loud moment is when the person started to speak
        level(v) { if (!spoke && v >= 0.5) { spoke = true; t.begin(); } },
        over: t.over,
        drop() { clearInterval(reveal); t.drop(); },
        heard(text) {
          if (!t.rec.ms) t.over();
          t.rec.text = text;
          const parts = text.split(/(\s+)/), n = parts.filter(counted).length;
          if (reduce || n < 2) return void (t.p.textContent = text);
          // the words land one after another, the newest red with the caret after it (the speech
          // model gives no partial words, so they land as the turn ends)
          let k = 0;
          const step = () => {
            if (k >= n) { clearInterval(reveal); return void (t.p.textContent = text); }
            const i = after(parts, ++k);
            t.p.replaceChildren(parts.slice(0, i - 1).join(''), el('span', 'w', parts[i - 1]), el('span', 'caret'));
          };
          step();
          reveal = setInterval(step, Math.min(70, 900 / n));
        },
      };
    },

    /** Their turn: the pen where the answer will be, then the words in faint ink, said word by word. */
    them() {
      const t = turn('them'), pen = el('div', 'pen');
      t.p.append(pen);
      let written = '', sentences = [], k = 0, own = false, playing = false, done = false, cut = false;
      // shown and counted: the sentences given to the voice, exactly as they are said (until the
      // first one, the pen writes on); a model that answers aloud by itself (`own`) says what it
      // writes, all of it once its sound plays. Nothing is said before the first sentence plays.
      const parts = () => (sentences.length ? sentences.join(' ') : own || done ? written : '').split(/(\s+)/);
      const said = ps => done ? Infinity : sentences.length ? k : own && playing ? ps.filter(counted).length : 0;
      const show = () => { const ps = parts(); if (!cut && ps.join('')) paint(t.p, ps, said(ps)); };
      return {
        get pen() { return pen.isConnected ? pen : null; },
        write(text) { t.rec.text = text; written = text.replace(/[*`]/g, ''); show(); },
        sentence(text) { sentences.push(text); show(); },
        // the voice is ready; `aloud`: the model says its own words
        voice(aloud) { own = aloud; show(); },
        // its sound has started: the turn starts now
        playing() { if (!playing) t.begin(); playing = true; show(); },
        // never back: a count only grows
        spoken(n) { k = Math.max(k, n); show(); },
        // all said: the line fills
        end() { if (cut) return; t.over(); done = true; show(); },
        drop: t.drop,
        /** Cut where the voice was; what was said (empty if nothing was), with the mark and the ghost. */
        cut(by = '') {
          if (cut) return t.rec.said ?? '';
          const ps = sentences.length || own ? parts() : written.split(/(\s+)/), n = Math.min(said(ps), ps.length);
          cut = true;
          t.over();
          t.rec.said = ps.slice(0, after(ps, n)).join('');
          paint(t.p, ps, n, true);
          if (by) t.ln.append(el('small', '', by));
          return t.rec.said;
        },
      };
    },
    clock: () => clock(since()),
  };
  return call;
}

const length = ms => { const s = Math.round(ms / 1000); return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min${s % 60 ? ` ${s % 60} s` : ''}`; };
const hhmm = secs => new Date(secs * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });

/** The whole call as plain text, a line per turn, for Copy. */
export function callText(c) {
  const n = nameOf(c.model);
  return c.turns.map(t => `${clock(t.at)} ${t.who === 'you' ? 'You' : n}: ${t.said != null ? `${t.said}…` : t.text}`).join('\n');
}

/** The card a call leaves in the conversation: face, length, who talked when, the last three lines, Open and Copy. */
export function callCard(c, { open, copy }) {
  const box = el('div', 'callc'), crew = crewOf(c.model), n = nameOf(c.model), top = el('div', 'top');
  const pic = crew.small ? Object.assign(el('img'), { src: crew.small, alt: '' }) : el('span', 'disc');
  if (!crew.small) pic.append(wing());
  const lines = c.turns.length, meta = el('div');
  meta.append(el('b', '', `Call with ${n}`), el('span', '', `${length(c.ms)}, ${lines} ${lines === 1 ? 'line' : 'lines'}, ${hhmm(c.started)}`));
  const tile = el('span', 'tile');
  tile.append(ic('phone'));
  top.append(pic, meta, tile);
  // two tracks: theirs, then yours, each turn a bar where it fell in the call
  const strip = el('div', 'mrib'), theirs = el('i'), yours = el('i', 'y');
  for (const t of c.turns) {
    const b = el('b'), span = Math.max(1, c.ms);
    b.style.setProperty('left', `${Math.min(99, t.at / span * 100).toFixed(2)}%`);
    b.style.setProperty('width', `${Math.max(1, Math.min(100, t.ms / span * 100)).toFixed(2)}%`);
    (t.who === 'you' ? yours : theirs).append(b);
  }
  strip.append(theirs, yours);
  const lns = el('div', 'lns');
  lns.append(...c.turns.slice(-3).map(lineEl));
  const foot = el('div', 'cf'), openBtn = el('button', 'tog'), copyBtn = el('button', 'hb');
  openBtn.type = copyBtn.type = 'button';
  openBtn.append(ic('max'), 'Open');
  copyBtn.append(ic('copy'));
  copyBtn.setAttribute('aria-label', 'Copy the call');
  openBtn.addEventListener('click', () => open());
  copyBtn.addEventListener('click', () => copy(callText(c)));
  foot.append(openBtn, copyBtn, el('span', 'grow'));
  if (lines > 3) foot.append(`${lines - 3} ${lines - 3 === 1 ? 'line' : 'lines'} before`);
  box.append(top, strip, lns, foot);
  return box;
}
