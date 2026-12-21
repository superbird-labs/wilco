// The Models page: the crew. The bay (the graphics card and memory drawn as two
// holds, whoever is aboard parked in them at their real size), a portrait card per
// model, a model's dossier with its test flight. Names come from disk: text only.
// The live picture changes the pieces in place, so a scan line, a hover and the keys stay put.
import { el, short, mb, afterLine } from '../now.js';
import { NAME } from '../roles.js';
import { wing } from '../look/wing.js';
import { ic } from '../look/icons.js';
import { crewOf, setLooks } from '../look/crew.js';
import { FIT } from '../more.js';

const ROLE = { ...NAME, draw: 'Draws' };
/* what a model does, in this order; the Library's filters (talk see hear speak draw) match these */
const DOES = { talk: 'Talks', see: 'Sees', hear: 'Hears', speak: 'Speaks', draw: 'Draws' };
export const doesOf = m => {
  const c = m.can ?? {};
  const on = { talk: c.talk || c.both, see: c.see || m.inputs?.includes('image'), hear: c.listen || c.both, speak: c.voice || c.both, draw: m.roles?.includes('draw') };
  return Object.keys(DOES).filter(k => on[k]).map(k => DOES[k]);
};
const LOADING = ['Loading', 'Waking', 'Starting'];
const pct = p => `${Math.round((p || 0) * 100)}%`;
const gb1 = b => ((b ?? 0) / 2 ** 30).toFixed(1);
const THIN = 30;  // px: a block this thin carries no face; its name goes on the tick line under the hold

/* a model's name as the crew knows it, else from its id */
export const nameOf = id => crewOf(id).name || short(id);
/* "MiniCPM5-15B-A2.5B-Q4_K_M" is "15B-A2.5B, Q4_K_M"; whatever cannot be read from the id is left out */
const QUANT = /(?:^|[-_.])(I?Q\d\w*|F16|F32|BF16)$/i;
export const quantOf = id => QUANT.exec(id)?.[1] ?? '';
export function fileLine(id, size) {
  const params = /(?:^|-)(E?\d+(?:\.\d+)?[BM](?:-A\d+(?:\.\d+)?B)?)(?=-|_|$)/i.exec(id)?.[1];
  return [params, quantOf(id), mb(size)].filter(Boolean).join(', ');
}

/* the card's file line: the size never splits across lines */
function fileEl(m) {
  const full = fileLine(m.id, m.size), size = mb(m.size);
  const p = el('p', 'file', full.endsWith(size) ? full.slice(0, full.length - size.length) : full);
  if (full.endsWith(size)) p.append(el('span', 'size', size));
  return p;
}

/* test flight speeds, kept per model on this computer */
const SPEED = 'wilco.speed';
const speeds = () => { try { return JSON.parse(localStorage.getItem(SPEED)) || {}; } catch { return {}; } };
const keepSpeed = (id, s) => localStorage.setItem(SPEED, JSON.stringify({ ...speeds(), [id]: s }));
const grouped = x => x.toLocaleString('en-GB');

/* the dossier's facts: what the file and the model card say, the tool check and the test flights here */
export function factsOf(m) {
  const f = m.facts ?? {};
  const unknown = 'Not known';
  const langs = f.languages?.length ? f.languages.join(', ') : f.languages_said ?? (f.card ? 'Not listed on its card' : unknown);
  // the check on this computer wins over what the card or the template says
  const tools = m.tool_check ?? f.tools;
  const toolWords = m.tool_check === true ? 'Yes, it passed the tool check on this computer'
    : m.tool_check === false ? 'No, it failed the tool check on this computer'
    : f.tools ? `Yes, says its ${f.tools_from ?? 'model card'}` : unknown;
  const can = [f.talks && 'talk', f.thinks && 'think', (f.sees || m.inputs?.includes('image')) && 'see pictures',
    (f.hears || m.inputs?.includes('audio')) && 'hear', f.speaks && 'speak', tools && 'use tools', m.roles?.includes('draw') && 'draw'].filter(Boolean).join(', ');
  const ctx = f.context ? `${grouped(f.context)} tokens${m.context && m.context !== f.context ? `, runs with ${grouped(m.context)}` : ''}` : m.context ? `${grouped(m.context)} tokens` : unknown;
  const speed = speeds()[m.id];
  return [
    ['Languages', langs],
    ['Can', can.charAt(0).toUpperCase() + can.slice(1) || unknown],
    ['Tools', toolWords],
    ['Context', ctx],
    ['Size', [f.params && `${f.params} parameters`, f.quant || quantOf(m.id), `${mb(m.size)} on disk`].filter(Boolean).join(', ')],
    ['Licence', f.licence || unknown],
    ...(f.maker ? [['Made by', f.maker]] : []),
    ['Speed here', speed == null ? 'Not measured yet' : `${speed.toFixed(1)} tokens a second`],
  ];
}

/* a model's face: its crew portrait, or the wing for one the person added */
function face(id, cls) {
  const c = crewOf(id), f = c.small || c.face;
  if (f) return Object.assign(el('img', cls), { src: f, alt: '' });
  const w = wing();
  w.classList.add(cls);
  return w;
}
const thingName = t => (t.kind === 'model' ? nameOf(t.id) : t.name);

/* where a model of `size` bytes sits on this machine: on the card first, the rest in memory */
export function fitOf(size, memory) {
  const card = memory?.gpu_total ?? 0, ram = memory?.ram_total ?? 0;
  const g = Math.min(size, card), r = size - g;
  // shortcut: the model's files only, not its context memory
  const word = !ram ? '' : !card ? 'On the processor' : size <= card ? 'On the card' : size <= card + ram ? 'Split with memory' : 'Too big for this computer';
  return { g, r, word, card, ram };
}
/* the bars drawn from the same fit word the card shows, so they cannot disagree */
export function barsOf(m, memory) {
  const card = memory?.gpu_total ?? 0, ram = memory?.ram_total ?? 0;
  const g = m.fit === 'TooBig' ? card : Math.min(m.size, card);
  const r = m.fit === 'Fast' ? 0 : m.fit === 'TooBig' ? ram : m.size - g;
  return { g, r, card, ram };
}
/* two hairlines: what it takes of the card, and of the memory */
export function fitBars({ g, r, card, ram }) {
  const tb = el('span', 'tb');
  tb.title = 'Graphics card, memory';
  for (const part of [card ? g / card : 0, ram ? r / ram : 0]) {
    const i = el('i'), b = el('b');
    i.style.setProperty('--w', `${Math.min(100, 100 * part)}%`);
    b.append(i);
    tb.append(b);
  }
  return tb;
}

/* the blocks of one hold, from the live picture */
function partsOf(things, key, T, used, first) {
  const mine = things.filter(t => t[key] > 0
    // a model coming aboard before it holds any bytes still shows, in the first hold
    || (LOADING.includes(t.state) && !t.gpu && !t.ram && first));
  const ours = mine.filter(t => t.state !== 'Planned').reduce((a, t) => a + t[key], 0);
  const parts = [];
  const other = Math.max(0, used - ours);
  if (other / T > 0.005) parts.push({ k: 'other', cls: 'other', bytes: other, name: 'Other apps', words: mb(other), title: `Other apps, ${mb(other)}` });
  let taken = 0;
  for (const t of mine) {
    const name = thingName(t), b = t[key];
    if (t.state === 'Planned') {
      parts.push({ k: `g:${t.id}`, id: t.id, cls: 'ghost', bytes: b, face: t.id, name, words: `${mb(b)} it would take` });
      taken += b;
    } else if (LOADING.includes(t.state)) {
      parts.push({ k: `m:${t.id}`, id: t.id, cls: 'loading', bytes: b, face: t.id, name, words: `Loading ${pct(t.progress)}`, tick: true });
      // shortcut: the engine says how far along it is, not how big it ends up in each hold; the rest is estimated from that
      const rest = t.progress > 0 && t.progress < 1 ? (b * (1 - t.progress)) / t.progress : 0;
      if (rest / T > 0.005) {
        parts.push({ k: `g:${t.id}`, id: t.id, cls: 'ghost', bytes: rest, name: '', words: `${mb(rest)} still to come` });
        taken += rest;
      }
    } else parts.push({ k: `m:${t.id}`, id: t.id, cls: 'm', bytes: b, face: t.id, name, words: mb(b), tick: true });
  }
  const free = T - Math.max(used, ours) - taken;
  if (free / T > 0.005) parts.push({ k: 'free', cls: 'free', bytes: free, name: '', words: `${mb(free)} free` });
  return parts;
}

/* one hold: its blocks kept, moved and resized in place; thin ones named on the tick line */
function syncHold(h, tiny, parts, T) {
  const old = new Map([...h.children].map(c => [c.dataset.k, c]));
  parts.forEach((p, i) => {
    let b = old.get(p.k);
    old.delete(p.k);
    if (!b || b.dataset.cls !== p.cls) {
      b?.remove();
      b = el('div');
      b.dataset.k = p.k;
      b.dataset.cls = p.cls;
      if (p.id) b.dataset.id = p.id;
      if (p.face) b.append(face(p.face, 'face'));
      const tx = el('span', 'tx');
      tx.append(el('b'), el('small'));
      b.append(tx);
    }
    b.className = `blk ${p.cls}`;
    b.style.setProperty('--w', `${(100 * p.bytes) / T}%`);
    b.title = p.title ?? (p.name ? `${p.name}, ${p.words}` : p.words);
    b.querySelector('.tx b').textContent = p.name;
    b.querySelector('.tx small').textContent = p.words;
    if (h.children[i] !== b) h.insertBefore(b, h.children[i] ?? null);
  });
  for (const b of old.values()) b.remove();
  // the tick line: models too thin to carry their own name, named where the first of them starts
  const W = h.clientWidth;
  let x = 0, at = -1;
  const thin = [];
  for (const p of parts) {
    if (p.tick && W && (p.bytes / T) * W <= THIN) { if (at < 0) at = x; thin.push(`${p.name} ${mb(p.bytes)}`); }
    x += p.bytes;
  }
  tiny.hidden = !thin.length;
  tiny.firstChild.textContent = thin.join(', ');
  const left = at / T > 0.5;
  tiny.firstChild.classList.toggle('r', left);
  tiny.firstChild.style.setProperty('--x', `${(100 * (left ? T - at : at)) / T}%`);
}

/**
 * The bay into `box`: a hold per kind of memory, each model a block as wide as the bytes it holds there.
 * `total` overrides the holds' sizes ({gpu?, ram}); a thing in state 'Planned' is drawn dashed, the room it would take.
 * Drawn again with a new picture, the blocks stay the same elements.
 */
export function drawBay(box, now, total = {}) {
  const m = now?.memory ?? {};
  const card = total.gpu ?? m.gpu_total, ram = total.ram ?? m.ram_total;
  box.hidden = !ram;
  if (!ram) { delete box.dataset.shape; return box.replaceChildren(); }
  const shape = card ? 'card' : 'memory';
  if (box.dataset.shape !== shape) {
    box.dataset.shape = shape;
    const label = name => { const hl = el('div', 'hl'); hl.append(el('b', '', name), el('span')); return hl; };
    const tiny = () => { const t = el('div', 'tiny'); t.append(el('span')); return t; };
    box.replaceChildren(label('Graphics card'), card ? el('div', 'hold card') : el('span'), tiny(), label('Memory'), el('div', 'hold mem'), tiny());
  }
  const [cardHl, cardHold, cardTiny, memHl, memHold, memTiny] = box.children;
  const things = now.running || [];
  if (card) {
    cardHl.lastChild.textContent = `${gb1(m.gpu_used)} of ${gb1(card)} GB`;
    syncHold(cardHold, cardTiny, partsOf(things, 'gpu', card, m.gpu_used ?? 0, true), card);
  } else {
    cardHl.lastChild.textContent = 'No graphics card found';
    cardTiny.hidden = true;
  }
  memHl.lastChild.textContent = `${gb1(m.ram_used)} of ${gb1(ram)} GB`;
  syncHold(memHold, memTiny, partsOf(things, 'ram', ram, m.ram_used ?? 0, !card), ram);
}

/* ---------- the gauge (s14 C): a hold as a dial from the jet's cockpit, marked in gigabytes ---------- */
const NS = 'http://www.w3.org/2000/svg';
const S = (tag, attrs, text) => {
  const e = document.createElementNS(NS, tag);
  for (const k in attrs) e.setAttribute(k, attrs[k]);
  if (text != null) e.textContent = text;
  return e;
};
/**
 * One hold (from now.js holdsOf) as a half dial: an arc per thing as long as its share, the loading one red with
 * the room still to come dashed, each face outside the rim on a short line, "n GB free" big in the middle.
 */
export function drawGauge(h, { R = 150, sw = 22, fpx = 36, W = 420 } = {}) {
  const G = 2 ** 30, total = h.total / G;
  const cy = R + 76 + fpx, cx = W / 2;  // room over the dial for the words over the faces
  const svg = S('svg', { class: 'gauge', viewBox: `0 0 ${W} ${cy + 44}`, role: 'img', 'aria-label': `${h.name}, ${mb(h.free)} free` });
  svg.dataset.hold = h.key;
  const pt = (f, r) => [cx + r * Math.cos(Math.PI * (1 - f)), cy - r * Math.sin(Math.PI * (1 - f))];
  const arc = (f0, f1, attrs) => {
    const [x0, y0] = pt(f0, R), [x1, y1] = pt(f1, R);
    const p = S('path', { d: `M${x0} ${y0} A${R} ${R} 0 0 1 ${x1} ${y1}`, fill: 'none', 'stroke-width': sw, ...attrs });
    svg.append(p);
    return p;
  };
  arc(0, 1, { class: 'rim' });
  // the scale: a tick per gigabyte (per 5 or 10 on a big memory), numbers inside the rim, none under the big number
  const step = total > 40 ? 10 : total > 8 ? 5 : 1;
  for (let g = step; g < total - step / 4; g += step) {
    const f = g / total, [a, b] = pt(f, R - sw / 2 - 3), [c, d] = pt(f, R - sw / 2 - 9), [tx, ty] = pt(f, R - sw / 2 - 20);
    svg.append(S('line', { class: 'tk', x1: a, y1: b, x2: c, y2: d }));
    if (ty < cy - 0.22 * R - 14) svg.append(S('text', { class: 'tn', x: tx, y: ty + 4 }, String(g)));
  }
  for (const f of [0, 1]) svg.append(S('text', { class: 'tn', x: pt(f, R)[0], y: cy + 16 }, String(Math.round(f * total))));
  // the desktop first, then whoever is in, the loading ones last so their dashed rest runs into the free room
  const gap = 0.006, marks = [];
  let at = h.other;
  if (h.other / h.total > 0.005) arc(gap, Math.max(gap * 2, h.other / h.total - gap), { class: 'arc other' });
  for (const x of [...h.things].sort((a, b) => a.live - b.live)) {
    const f0 = at / h.total, f1 = (at + x.gb) / h.total;
    at += x.gb;
    const p = arc(f0 + gap, Math.max(f0 + gap * 2, f1 - gap), { class: `arc${x.live ? ' live' : ''}` });
    p.dataset.id = x.id;
    const end = Math.min(1, (at + x.will - x.gb) / h.total) - gap;
    if (x.will > x.gb && end > f1 + gap) arc(f1 + gap, end, { class: 'rest', 'stroke-width': 1.5, 'stroke-dasharray': '3 3' });
    marks.push({ x, real: (f0 + f1) / 2, f: (f0 + f1) / 2 });
  }
  // faces stand outside the rim; ones that would touch are pushed apart along it, all kept on the dial
  const RL = R + sw / 2 + 12 + fpx / 2, min = Math.max(fpx + 8, 84) / RL / Math.PI;
  for (let i = 1; i < marks.length; i++) marks[i].f = Math.max(marks[i].f, marks[i - 1].f + min);
  const over = (marks.at(-1)?.f ?? 0) - 1;
  if (over > 0) for (const m of marks) m.f = Math.max(0, m.f - over);
  marks.forEach((m, i) => {
    const [ax, ay] = pt(m.real, R + sw / 2 + 1), [fx, fy] = pt(m.f, RL), [bx, by] = pt(m.f, RL - fpx / 2 - 1);
    svg.append(S('line', { class: `lead${m.x.live ? ' live' : ''}`, x1: ax, y1: ay, x2: bx, y2: by }));
    const c = crewOf(m.x.id), f = c.small || c.face;
    const box = { x: fx - fpx / 2, y: fy - fpx / 2, width: fpx, height: fpx };
    if (f) {
      const id = `face-${h.key}-${i}`, cp = S('clipPath', { id });
      cp.append(S('circle', { cx: fx, cy: fy, r: fpx / 2 }));
      svg.append(cp, S('image', { class: 'face', href: f, ...box, preserveAspectRatio: 'xMidYMid slice', 'clip-path': `url(#${id})` }));
    } else {
      // one the person added: the wing
      const w = wing();
      for (const k in box) w.setAttribute(k, box[k]);
      w.classList.add('face');
      svg.append(w);
    }
    if (m.x.live) svg.append(S('circle', { class: 'ring', cx: fx, cy: fy, r: fpx / 2 + 1 }));
    // the words over the face, so none run off the dial's sides
    const tx = fx, ty = fy - fpx / 2 - 22, anchor = 'middle';
    svg.append(S('text', { class: 'nm', x: tx, y: ty, 'text-anchor': anchor }, m.x.name));
    svg.append(S('text', { class: `gbt${m.x.live ? ' live' : ''}`, x: tx, y: ty + 14, 'text-anchor': anchor }, m.x.live ? `${m.x.about ? 'about ' : ''}${mb(m.x.gb)}, ${pct(m.x.t.progress)}` : mb(m.x.gb)));
  });
  const big = S('text', { class: 'big', x: cx, y: cy - 4 }, `${mb(h.free)} free`);
  big.style.setProperty('font-size', `${Math.min(32, (2 * (R - sw / 2 - 12)) / 8.2)}px`);
  svg.append(big, S('text', { class: 'sub', x: cx, y: cy + 20 }, `${gb1(h.used)} of ${gb1(h.total)} GB used`));
  const after = afterLine(h);
  if (after) svg.append(S('text', { class: 'sub', x: cx, y: cy + 38 }, after));
  return svg;
}

/* the Models page: the board, the dossier at #models/<id>; `remove(id, button)` takes one off the list */
export function setupCrew({ root, invoke, Channel, remove, look }) {
  const $ = s => root.querySelector(s);
  let noDraw = null;  // the line saying why this computer cannot draw, if it cannot
  let models = [], now = null, kind = 'all', open = null, flight = null, drawn = '';
  // a pressed Load now or Wake stays pressed until the model's state moves
  const pressed = new Map();
  const tell = e => { for (const p of root.querySelectorAll('.crew-page .said, .dossier-page .said')) p.textContent = String(e); };
  const fit = size => fitOf(size, now?.memory);

  /* what a model is doing: [data-state, the word] — the live picture wins over the list */
  function stateOf(m) {
    const t = now?.running?.find(x => x.kind === 'model' && x.id === m.id);
    const s = t ? t.state : now ? '' : { Loaded: 'Ready', Loading: 'Loading' }[m.state?.kind] ?? '';
    if (s === 'Failed') return ['failed', 'Could not load'];
    if (LOADING.includes(s)) return ['loading', `Loading ${pct(t?.progress ?? m.state?.progress)}`];
    if (s === 'Ready' || s === 'Unloading') return ['in-memory', 'In memory'];
    return ['asleep', 'Asleep'];
  }
  const jobs = m => m.roles.map(r => ROLE[r]).filter(Boolean);
  const btn = (cls, label, on) => {
    const b = el('button', `b-btn ${cls}`, label);
    b.type = 'button';
    b.addEventListener('click', on);
    return b;
  };
  /* load or unload: the button says so, and stays pressed until the model's state moves */
  const act = (cmd, m, b, doing) => {
    const was = b.lastChild.textContent;
    pressed.set(`${cmd}:${m.id}`, stateOf(m)[0]);
    b.disabled = true;
    b.lastChild.textContent = doing;
    invoke(cmd, { id: m.id }).catch(e => { tell(e); pressed.delete(`${cmd}:${m.id}`); b.disabled = false; b.lastChild.textContent = was; });
  };
  // whether a press of `cmd` on `m` still waits for its state to move
  const waiting = (cmd, m) => {
    const k = `${cmd}:${m.id}`;
    if (pressed.has(k) && pressed.get(k) !== stateOf(m)[0]) pressed.delete(k);
    return pressed.has(k);
  };

  /* the board: a portrait card per model */
  const dossierOf = id => { location.hash = `models/${encodeURIComponent(id)}`; };
  function member(m) {
    const a = el('article', 'member on-art');  // the portrait's words stay light on paper
    a.dataset.id = m.id;
    const por = el('div', 'por');
    const f = crewOf(m.id).face;
    if (f) {
      const i = el('i');
      i.style.setProperty('--pic', `url("${f}")`);
      por.append(i);
    } else por.append(wing());
    por.append(el('span', 'state'));
    // the portrait opens Make it yours (and not the dossier)
    por.tabIndex = 0;
    por.setAttribute('role', 'button');
    por.setAttribute('aria-label', `Make ${nameOf(m.id)} yours`);
    por.addEventListener('click', e => { e.stopPropagation(); look?.(m.id, por); });
    por.addEventListener('keydown', e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); e.stopPropagation(); look?.(m.id, por); } });
    const go = el('div', 'go');
    go.append(btn('b-primary wake', 'Wake', e => act('load', m, e.currentTarget, 'Waking…')), btn('details', 'Details', () => dossierOf(m.id)));
    const info = el('div', 'info');
    const j = jobs(m), does = doesOf(m);
    info.append(el('h3', '', nameOf(m.id)), ...(does.length ? [el('p', 'does', does.join(', '))] : []), fileEl(m), el('p', 'who', crewOf(m.id).line),
      el('p', j.length ? 'roles' : 'roles none', j.join(', ') || 'No job yet'));
    if (FIT[m.fit]) {
      const row = el('div', 'fitrow');
      row.append(fitBars(barsOf(m, now?.memory)), FIT[m.fit]);
      info.append(row);
    }
    a.append(por, go, info);
    a.addEventListener('click', e => { if (!e.target.closest('button')) dossierOf(m.id); });
    setState(a, m);
    return a;
  }
  /* a card follows the live picture in place */
  function setState(a, m) {
    const [state, word] = stateOf(m);
    a.querySelector('.state').textContent = word;
    if (a.dataset.state === state) return;
    a.dataset.state = state;
    a.querySelector('.por').classList.toggle('scan', state === 'loading');
    const wake = a.querySelector('.wake');
    wake.hidden = state !== 'asleep';
    if (!waiting('load', m)) { wake.disabled = false; wake.textContent = 'Wake'; }
    a.querySelector('.details').className = `b-btn details ${state === 'asleep' ? 'b-secondary' : 'b-primary'}`;
  }
  function drawBoard() {
    const q = $('#crew-search').value.trim().toLowerCase();
    const shown = models.filter(m => !(noDraw && m.roles?.includes('draw')) && (kind === 'all' || doesOf(m).includes(DOES[kind])) && m.id.toLowerCase().includes(q));
    // the cards are made again only when who is shown, or the machine's size, changes
    const key = JSON.stringify([shown.map(m => m.id), now?.memory?.gpu_total, now?.memory?.ram_total]);
    const crew = $('.crew-page .crew');
    if (key !== drawn) {
      drawn = key;
      crew.replaceChildren(...shown.map(member));
    } else for (const a of crew.children) setState(a, models.find(m => m.id === a.dataset.id));
    $('.crew-page .nobody').hidden = !models.length || shown.length > 0;
    $('.crew-page .muted').textContent = models.length ? `${models.length} on this computer, ${gb1(models.reduce((a, m) => a + m.size, 0))} GB on disk` : '';
  }
  for (const b of root.querySelectorAll('.tools .seg button')) b.addEventListener('click', () => {
    kind = b.dataset.kind;
    for (const x of root.querySelectorAll('.tools .seg button')) x.setAttribute('aria-pressed', String(x === b));
    drawBoard();
  });
  $('#crew-search').addEventListener('input', drawBoard);
  invoke('can').then(c => {
    noDraw = c?.draw ?? null;
    if (noDraw) { root.querySelector('.tools .seg [data-kind="draw"]').hidden = true; drawBoard(); }
  }).catch(() => {});
  $('.dos .big').addEventListener('click', () => { if (open) look?.(open, $('.dos .big')); });
  $('.dos .big').addEventListener('keydown', e => { if ((e.key === 'Enter' || e.key === ' ') && open) { e.preventDefault(); look?.(open, $('.dos .big')); } });
  for (const b of root.querySelectorAll('.crew-page header .seg button')) b.addEventListener('click', () => {
    $('.crew-page').dataset.show = b.dataset.show;
    for (const x of root.querySelectorAll('.crew-page header .seg button')) x.setAttribute('aria-pressed', String(x === b));
  });

  /* the dossier */
  function drawDossier() {
    const m = models.find(x => x.id === open);
    if (!m) return;
    const d = $('.dossier-page');
    const f = crewOf(m.id).face, big = $('.dos .big');
    big.replaceChildren();
    big.classList.toggle('none', !f);
    big.tabIndex = 0;
    big.setAttribute('role', 'button');
    big.setAttribute('aria-label', `Make ${nameOf(m.id)} yours`);
    if (f) big.style.setProperty('--pic', `url("${f}")`);
    else big.append(wing());
    const h = $('#dossier-h');
    h.textContent = m.id;
    h.dataset.t = m.id;
    d.querySelector('.who').textContent = crewOf(m.id).line;
    d.querySelector('.meta').textContent = m.facts?.good_at ?? '';
    $('.does-list').replaceChildren(...factsOf(m).map(([k, v]) => {
      const r = el('div', 'fact');
      r.append(el('b', '', k), el('span', '', v));
      return r;
    }));
    const j = jobs(m);
    $('.chips').replaceChildren(...(j.length ? j.map(x => el('span', '', x)) : [el('span', 'none', 'No job yet')]));
    // Remove from list: a job using it would be refused, so the button says which job instead
    const off = $('#remove');
    off.disabled = j.length > 0;
    off.title = j.length ? `Used for ${j.join(', ')}. Choose another model for that job first.` : '';
    drawLive();
    drawFlight();
  }
  /* the parts of the dossier that follow the live picture */
  function drawLive() {
    const m = models.find(x => x.id === open);
    if (!m) return;
    const [state] = stateOf(m);
    const aboard = state === 'in-memory' || state === 'loading';
    // the room it would take now: what is free on the card, the rest in memory
    const m0 = now?.memory ?? {}, cardFree = Math.max(0, (m0.gpu_total ?? 0) - (m0.gpu_used ?? 0));
    const f = { ...fit(m.size), g: Math.min(m.size, cardFree) };
    f.r = m.size - f.g;
    const mini = $('.mini');
    mini.querySelector('.hd span').textContent = f.word && f.word !== 'Too big for this computer'
      ? [f.g && `${mb(f.g)} card`, f.r && `${mb(f.r)} memory`].filter(Boolean).join(', ') : f.word;
    const ghost = aboard || !f.ram ? [] : [{ kind: 'model', id: m.id, name: m.id, state: 'Planned', gpu: f.g, ram: f.r }];
    drawBay(mini.querySelector('.bay'), now && { ...now, running: [...now.running, ...ghost] });
    mini.querySelector('p').textContent = aboard ? 'It is aboard now.' : 'Dashed is the room it would take.';
    const load = $('#load-now'), unload = $('#unload');
    load.hidden = aboard;
    unload.hidden = !aboard;
    $('.acts3 .note').hidden = aboard;
    if (!waiting('load', m)) { load.disabled = false; load.lastChild.textContent = 'Load now'; }
    if (!waiting('unload', m)) { unload.disabled = false; unload.lastChild.textContent = 'Unload'; }
    // the engine answers one thing at a time: a flight would cut an answer off
    const busy = now?.using?.some(u => u.doing === 'answering');
    const fly = $('#fly');
    if (flight?.state !== 'flying') {
      fly.disabled = !!busy;
      fly.title = busy ? 'Wait for the answer to end.' : '';
    }
  }
  const opened = () => models.find(x => x.id === open);
  $('#load-now').addEventListener('click', e => act('load', opened(), e.currentTarget, 'Loading…'));
  $('#unload').addEventListener('click', e => act('unload', opened(), e.currentTarget, 'Unloading…'));
  $('#remove').addEventListener('click', e => remove(open, e.currentTarget));

  /* the test flight: the same question every time, its answer streamed with its live speed, then the measured one */
  const secs = ms => (ms / 1000).toFixed(1);
  function drawFlight() {
    const fl = $('.flight'), mine = flight?.id === open ? flight : null;
    fl.dataset.state = mine?.state ?? '';
    fl.querySelector('.st').textContent = { flying: 'Flying', failed: 'Could not fly' }[mine?.state] ?? '';
    fl.querySelector('.ans').textContent = mine?.state === 'failed' ? mine.error : mine?.text ?? '';
    const read = fl.querySelector('.read');
    const live = mine?.state === 'flying' && mine.first;
    read.hidden = !(live || mine?.state === 'done');
    fl.querySelector('.how').hidden = read.hidden;
    if (!read.hidden) {
      // while it flies: pieces as they arrive over the time since the first (the engine streams one token a piece,
      // so a piece stands for a token); landed: the engine's own count
      const went = (mine.last - mine.first) / 1000;
      const speed = mine.state === 'done' && mine.speed != null ? mine.speed : went > 0 ? (mine.pieces - 1) / went : null;
      const [b, tokens, first, how] = read.children;
      b.replaceChildren(speed == null ? '…' : speed.toFixed(1), el('small', '', 'tokens a second'));
      const n = mine.state === 'done' ? mine.tokens ?? mine.pieces : mine.pieces;
      tokens.textContent = `${n} token${n === 1 ? '' : 's'}`;
      first.textContent = mine.first ? `first word after ${secs(mine.first - mine.t0)} s` : '';
      how.textContent = mine.state === 'done' ? 'measured just now' : '';
    }
    // the tool check, run once the flight lands
    const uses = fl.querySelector('.uses');
    const said = mine?.checking ? 'Checking tools…' : mine?.stopped ? 'Tool check stopped.' : mine?.uses == null ? mine?.unchecked && `Could not check tools: ${mine.unchecked}` : `Uses tools: ${mine.uses ? 'yes' : 'no'}`;
    uses.hidden = mine?.state !== 'done' || !said;
    uses.textContent = said || '';
    const fly = $('#fly');
    if (mine?.state === 'flying' || mine?.checking) {
      fly.replaceChildren(ic('stop'), 'Stop');
      fly.disabled = false;
      fly.title = '';
    } else fly.replaceChildren('Test flight');
  }
  $('#fly').addEventListener('click', () => {
    if ((flight?.state === 'flying' || flight?.checking) && flight.id === open) {
      // a check that ends on Stop says so, whatever error it ends with
      if (flight.checking) flight.stopped = true;
      return invoke('stop').catch(tell);
    }
    const on = new Channel(), f = { id: open, state: 'flying', text: '', speed: null, tokens: null, pieces: 0, t0: performance.now(), first: 0, last: 0 };
    flight = f;
    on.onmessage = ev => {
      if (flight !== f) return;
      if (ev.kind === 'Words') {
        f.last = performance.now();
        f.first ||= f.last;
        f.pieces++;
        f.text += ev.text;
      } else if (ev.kind === 'Done') {
        Object.assign(f, { state: 'done', speed: ev.per_second ?? null, tokens: ev.tokens ?? null });
        if (f.speed != null) keepSpeed(f.id, f.speed);
        if (f.id === open) drawDossier();
      }
      else if (ev.kind === 'Failed') Object.assign(f, { state: 'failed', error: ev.text });
      if (ev.kind === 'Done') {
        f.checking = true;
        invoke('tool_check', { id: f.id }).then(y => { f.uses = y; }, e => { f.unchecked = String(e); }).then(() => { f.checking = false; if (flight === f) drawFlight(); });
      }
      drawFlight();
      if (f.state !== 'flying') drawLive();
    };
    invoke('test_flight', { id: open, on }).catch(e => on.onmessage({ kind: 'Failed', text: String(e) }));
    drawFlight();
  });

  /* the person's own names, faces and lines; the cards are made again when they change */
  let lookKey = '';
  async function loadLooks() {
    const got = await invoke('looks').then(v => ({ v }), () => null);
    if (!got) return;  // unreadable: the old looks stay
    const l = got.v;
    const k = JSON.stringify(l);
    if (k === lookKey) return;
    lookKey = k;
    setLooks(l);
    drawn = '';
  }
  async function refresh() {
    await loadLooks();
    models = await invoke('models').catch(() => []);
    drawBoard();
    drawDossier();
  }
  return {
    refresh,
    /* read again (the panel may have changed them) and redraw */
    async looks() { await loadLooks(); drawBoard(); drawDossier(); },
    tell,
    models: () => models,
    /* `word`: the backend's fit word, so the bars never disagree with it */
    fitLine(size, word) {
      const f = word ? barsOf({ size, fit: word }, now?.memory) : fit(size);
      return f.ram ? [fitBars(f), f.r ? (f.g ? `${mb(f.g)} card, ${mb(f.r)} memory` : `${mb(f.r)} memory`) : `${mb(f.g)} card`] : [];
    },
    /* `id`: the dossier to show, or none for the board */
    async show(id) {
      open = id || null;
      if (open) {
        if (!models.some(m => m.id === open)) await refresh();
        if (!models.some(m => m.id === open)) return void (location.hash = 'models');
        drawDossier();
      } else {
        // the tick line needs the holds' width, which a hidden page does not have
        if (now) drawBay($('.crew-page .bay'), now);
        refresh();
      }
    },
    now(n) {
      now = n;
      drawBay($('.crew-page .bay'), now);
      drawBoard();
      drawLive();
    },
  };
}
