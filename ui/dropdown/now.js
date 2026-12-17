// What the machine is doing, live from the app: what is in memory and the
// memory it fills, shared by the dropdown's Models view and the full app's
// This computer. Names, errors and file names come from the computer and the
// internet: text only.
import { ic, tip } from './look/icons.js';

export const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};

export const mb = b => (b >= 2 ** 30 ? `${(b / 2 ** 30).toFixed(1)} GB` : `${Math.max(1, Math.round(b / 2 ** 20))} MB`);

/* a model's name as people glance at it: "qwen3.6-35b-a3b-fast" is "qwen3.6-35b" */
const TAIL = /-(GGUF|F32|F16|BF16|I?Q\d\w*|fast|it)$/i;
export function short(id) {
  let s = String(id), t;
  while ((t = s.replace(TAIL, '')) !== s) s = t;
  const p = s.split('-');
  // a bare version as the second word ("gemma-4") does not name the model: keep the size or kind after it
  return p.slice(0, /^\d+(\.\d+)?$/.test(p[1]) ? 3 : 2).join('-');
}

/* the app pushes the picture on every change; `on` gets each one */
export function watchNow(invoke, Channel, on) {
  const ch = new Channel();
  ch.onmessage = on;
  return invoke('watch_now', { on: ch }).catch(() => {});
}

/* the button's command and its arguments */
function run(act, invoke, Channel) {
  if (act.cmd === 'get_model') return invoke('get_model', { id: act.id, on: new Channel() });
  if (['unload', 'load'].includes(act.cmd)) return invoke(act.cmd, { id: act.id });
  return invoke(act.cmd);
}

const ACT_ICON = { unload: 'power', stop_voice: 'power', load: 'again', get_model: 'download', get_draw_engine: 'download' };
/* the one button of a running thing or a missing job; with `icons` (the panel) an icon with its
   word as a label on hover and focus, else the word */
export function button(act, { invoke, Channel, tell, icons = false }) {
  const b = el('button', icons ? 'act ib' : 'act', icons ? null : act.label);
  b.type = 'button';
  b.dataset.cmd = act.cmd;
  const say = words => (icons ? tip(b, words, '', 'end') : (b.textContent = words));
  if (icons) { const n = act.icon || ACT_ICON[act.cmd] || 'stop'; b.append(ic(n, 'act-' + n)); say(act.label); }
  b.addEventListener('click', () => {
    // pressed: it says so until the next picture replaces it
    b.disabled = true;
    say({ unload: 'Unloading…', load: 'Loading…', get_model: 'Starting…', get_draw_engine: 'Starting…' }[act.cmd] || 'Stopping…');
    run(act, invoke, Channel).catch(e => { b.disabled = false; say(act.label); tell(e); });
  });
  return b;
}

export const pct = p => `${Math.round((p || 0) * 100)}%`;
// a failure or a stop is read; a model in memory only glanced at
const SAY = ['Failed', 'Stalled', 'Stopped'];

/* fills `list` with one short item per running thing, each with its one button */
export function drawRunning(list, now, ctx) {
  const things = now?.running || [];
  list.replaceChildren(...things.map(t => {
    const li = el('li', 'run');
    li.dataset.kind = t.kind;
    li.dataset.state = t.state;
    li.dataset.id = t.id;
    const model = t.kind === 'model';
    // where its memory is, so it reads against the card's bar
    const where = [t.gpu && `${mb(t.gpu)} on the card`, t.ram && `${mb(t.ram)} in memory`].filter(Boolean).join(', ');
    const live = t.progress != null ? pct(t.progress)
      : model && t.state === 'Ready' ? where || 'in memory'
      : t.state === 'Ready' ? 'ready' : t.state.toLowerCase();
    if (ctx.face && model) li.append(ctx.face(t.id));
    li.append(el('span', 'name', model ? short(t.id) : t.name), el('span', 'live', live));
    li.title = `${model ? t.id : t.name}: ${t.text}`;
    // the whole sentence stays for readers of the page and the end-to-end check
    li.append(el('span', SAY.includes(t.state) ? 'meta' : 'meta hidden', t.text));
    if (t.progress != null) {
      const bar = el('span', 'bar');
      bar.style.setProperty('--done', String(t.progress));
      li.append(bar);
    }
    if (t.act) li.append(button(t.act, ctx));
    return li;
  }));
  if (!things.length) list.append(el('li', 'run quiet', now ? 'Nothing is running. Models load when they are asked.' : 'Finding out what is running…'));
}

/* the memory models fill: the graphics card when there is one, else the computer's */
export function drawMemory(box, now) {
  const m = now?.memory;
  box.hidden = !m;
  if (!m) return box.replaceChildren();
  const card = m.gpu_total != null;
  const [used, total] = card ? [m.gpu_used, m.gpu_total] : [m.ram_used, m.ram_total];
  const track = el('div', 'track');
  track.setAttribute('aria-hidden', 'true');
  let ours = 0;
  for (const t of (now.running || []).filter(t => t.kind === 'model')) {
    const b = card ? t.gpu : t.ram;
    if (!b) continue;
    ours += b;
    const seg = el('span', 'seg');
    seg.style.width = `${(100 * b) / total}%`;
    seg.title = `${short(t.id)}, ${mb(b)}`;
    track.append(seg);
  }
  // the rest of what is used: other programs, and the desktop itself
  const other = el('span', 'other');
  other.title = 'Other programs';
  other.style.width = `${(100 * Math.max(0, used - ours)) / total}%`;
  track.append(other);
  const label = el('div', 'mem-label');
  label.append(el('span', 'mem-what', card ? 'Graphics card memory' : 'Memory'), track, el('span', 'mem-n', `${mb(used)} used of ${mb(total)}`));
  box.replaceChildren(label);
}

/* ---------- what is in memory (s14 B, the cargo hold) ---------- */

const LOADS = ['Loading', 'Waking'];
const cap = s => s && s[0].toUpperCase() + s.slice(1);

/**
 * The holds from the live picture: the graphics card (when there is one), then memory. Each is
 * { key, name, total, used, things, other, free, toCome, loading }, a thing { t, id, name, what, gb, will, live }.
 * `sizeOf(id)` is a model's file size in bytes, when known; `nameOf(id)` its crew name.
 */
const SPLIT = new Map();  // a loading model's id: its card and memory shares, from when it was first seen loading
export function holdsOf(now, { sizeOf = () => 0, nameOf = short } = {}) {
  const m = now?.memory;
  if (!m?.ram_total) return [];
  const card = m.gpu_total != null;
  const running = now.running || [];
  // shortcut: the backend says a model's bytes only once it is in; while it loads, its file size split card first
  // and times its progress stands in, said as "about". Upgrade when watch_now sends bytes so far.
  const loadingIds = new Set(running.filter(t => t.kind === 'model' && LOADS.includes(t.state)).map(t => t.id));
  for (const id of SPLIT.keys()) if (!loadingIds.has(id)) SPLIT.delete(id);
  const plan = t => {
    const s = sizeOf(t.id) || 0;
    if (!s) return { gpu: 0, ram: 0 };
    // the split is fixed the first time it is seen loading: what has landed on the card since is its own, not room lost
    if (!SPLIT.has(t.id)) {
      const p = Math.min(t.progress || 0, 0.95), free = card ? Math.max(0, m.gpu_total - m.gpu_used) : 0;
      const g = Math.min(s, free / (1 - p), card ? m.gpu_total : 0);
      SPLIT.set(t.id, { gpu: g, ram: s - g });
    }
    return SPLIT.get(t.id);
  };
  const holds = [];
  for (const [key, name, total, used] of [card && ['gpu', 'Graphics card', m.gpu_total, m.gpu_used], ['ram', 'Memory', m.ram_total, m.ram_used]].filter(Boolean)) {
    const things = [];
    for (const t of running) {
      const model = t.kind === 'model', nm = model ? nameOf(t.id) : t.name;
      if (model && LOADS.includes(t.state)) {
        const will = plan(t)[key], p = t.progress || 0;
        // a size not known yet: it still shows, in the first hold, in words
        if (will || (!sizeOf(t.id) && !holds.length)) things.push({ t, id: t.id, name: nm, what: `${t.state}, ${pct(p)}`, gb: will * p, will, live: true, about: !!will });
      } else if (t[key] > 0) {
        const job = model ? cap(String(t.name).slice(String(t.id).length + 2)) : '';
        things.push({ t, id: t.id, name: nm, what: job, gb: t[key], will: 0, live: false });
      }
    }
    things.sort((a, b) => b.gb - a.gb);
    const ours = things.reduce((a, x) => a + x.gb, 0), free = Math.max(0, total - used);
    const toCome = things.reduce((a, x) => a + Math.max(0, x.will - x.gb), 0);
    holds.push({ key, name, total, used, things, other: Math.max(0, used - ours), free, toCome, loading: things.filter(x => x.live && x.will).map(x => x.name) });
  }
  return holds;
}

// "2.9 of 4.0 GB": the gigabytes as people read them at a glance
const gb1 = b => (b / 2 ** 30).toFixed(1);
const size = (b, of) => (of ? `${mb(b)} of ${mb(of)}` : mb(b));
/* what the free room says after its size: what is left once the loading ones are in */
export const afterLine = h => (h.toCome ? `about ${mb(Math.max(0, h.free - h.toCome))} once ${h.loading.join(' and ')} ${h.loading.length > 1 ? 'are' : 'is'} in` : '');

/* the desktop's mark: Lucide monitor */
function monitor() {
  const NS = 'http://www.w3.org/2000/svg', s = document.createElementNS(NS, 'svg');
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('class', 'ic');
  s.setAttribute('aria-hidden', 'true');
  for (const [tag, a] of [['rect', { width: 20, height: 14, x: 2, y: 3, rx: 2 }], ['path', { d: 'M8 21h8' }], ['path', { d: 'M12 17v4' }]]) {
    const e = document.createElementNS(NS, tag);
    for (const k in a) e.setAttribute(k, a[k]);
    s.append(e);
  }
  const d = el('span', 'fc other');
  d.append(s);
  return d;
}

/**
 * One hold drawn: its heading ("x of y GB used"), a thin total line, then (unless `rows` is false) a row per
 * thing in it: its face beside its own bar against the whole hold, name, job or "Loading, n%", size, its one button;
 * the desktop and other programs; and the free room. `ctx` is button()'s, plus face(id) and freeWords(h).
 */
export function drawHold(h, ctx, { rows = true } = {}) {
  const box = el('div', 'cargo');
  box.dataset.hold = h.key;
  const hh = el('div', 'hh'), n = el('span');
  n.append(el('em', null, `${gb1(h.used)} of ${gb1(h.total)} GB`), ' used');
  hh.append(el('b', null, h.name), n);
  const ttl = el('div', 'ttl');
  ttl.setAttribute('aria-hidden', 'true');
  const w = b => `${Math.min(100, (100 * b) / h.total)}%`;
  for (const [cls, b] of [['o', h.other], ...h.things.map(x => [x.live ? 'l' : '', x.gb])]) {
    if (!b) continue;
    const i = el('i', cls);
    i.style.width = w(b);
    ttl.append(i);
  }
  ttl.append(el('i', 'f'));
  box.append(hh, ttl);
  if (!rows) return box;
  const row = (cls, face, name, what, words, fill, rest, act) => {
    const r = el('div', `cr ${cls}`.trim());
    const top = el('div', 'top'), b = el('b', null, name);
    if (what) b.append(el('span', null, what));
    top.append(b, el('span', 'gb', words));
    const lane = el('div', 'lane');
    lane.setAttribute('aria-hidden', 'true');
    const i = el('i');
    i.style.width = w(fill);
    lane.append(i);
    if (rest) {
      const res = el('i', 'res');
      res.style.left = w(fill);
      res.style.width = w(rest);
      lane.append(res);
    }
    const st = el('div', 'stack');
    st.append(top, lane);
    r.append(face || el('span'), st, act || el('span'));
    box.append(r);
    return r;
  };
  for (const x of h.things) {
    const act = x.t.act && button(x.live ? { ...x.t.act, label: 'Stop', icon: 'x' } : x.t.act, { ...ctx, icons: true });
    const r = row(x.live ? 'live' : '', ctx.face(x.id), x.name, x.what, x.will ? `about ${size(x.gb, x.will)}` : x.gb ? mb(x.gb) : '', x.gb, Math.max(0, x.will - x.gb), act);
    r.dataset.id = x.id;
    r.title = x.t.kind === 'model' ? x.id : x.t.name;
  }
  if (h.other / h.total > 0.005) row('oth', monitor(), 'Desktop and other programs', '', mb(h.other), h.other, 0);
  row('fr', null, 'Free', afterLine(h) || ctx.freeWords?.(h) || '', mb(h.free), h.free, 0);
  return box;
}
