// The full app: a rail of pages and a stage. Today, Sessions (every sheet, by day,
// and the open one), Pictures, Models (the crew, see crew.js), and This computer. Everything a sheet holds is shown
// as text or a picture, never parsed as HTML.
import { render } from '../markdown.js';
import { setupBoard, NAME, speakerName } from '../roles.js';
import { watchNow, button, short, mb, holdsOf, drawHold } from '../now.js';
import { setupMore, afterRestart } from '../more.js';
import { ic } from '../look/icons.js';
import { wing } from '../look/wing.js';
import { crewOf } from '../look/crew.js';
import { icl } from './icons.js';
import { setupCrew, drawGauge, nameOf } from './crew.js';
import { setupLookEdit } from './look-edit.js';
import { setupSettings, sleepNote } from './settings.js';
import { setupWorkshop, MODES } from './workshop.js';
import { diffRows, codeRows } from './shop-code.js';
import { ansi } from './shop-term.js';
import { langOf } from './highlight.js';

const { invoke, Channel } = window.__TAURI__.core;
const $ = s => document.querySelector(s);
const $$ = s => [...document.querySelectorAll(s)];
const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); e.append(...kids); return e; };
const list = $('.sessions'), sheet = $('.sheet'), body = $('.sheet .body'), side = $('.sheet .side'), wide = $('.sheet .wide');
const confirmBox = $('.confirm');

let canHere = {};  // what this computer cannot do, by field: the one line shown instead (none: it works)
const canRead = invoke('can').then(c => { canHere = c || {}; }).catch(() => {});
let sheets = [], openId = null, routed = null, loading = null;  // routed: the session the address asked for, until it is shown
const pictures = new Map();  // sheet id/file -> data URL of the picture

const DID = { ask: 'Asked', draw: 'Drawn', listen: 'Heard', speak: 'Said' };
const KIND = { ask: 'msg', draw: 'pen', listen: 'wave', speak: 'vol' };
const GB = 2 ** 30;
const gb = b => { const g = b / GB; return g >= 10 || g % 1 < 0.05 ? g.toFixed(0) : g.toFixed(1); };
const EMPTY = 'Nothing yet. What you ask, draw and write down lands here.';
const IMAGE = /\.(png|jpe?g|webp|gif)$/i;

/* the rail and the pages: each page is a hash */
$('.rail .brand').prepend(wing());
for (const a of $$('[data-ic]')) a.prepend(ic(a.dataset.ic));
for (const s of $$('.search')) s.prepend(ic(s.closest('form.link') ? 'link' : 'search'));
$('#copy').append(ic('copy'));
$('#delete').append(ic('trash'));
$('.vitals h3').prepend(icl('plug'));
const PAGES = { today: 'today', sessions: 'sessions', pictures: 'pictures', computer: 'machine', models: 'crew', roles: 'roles', settings: 'settings', workshop: 'workshop' };
function route() {
  // models/<id> is a model's dossier, models/add is Add a model
  const [want, ...sub] = location.hash.slice(1).split('/');
  const key = Object.hasOwn(PAGES, want) ? want : 'today';
  let id = '';
  // a malformed id in the address goes to the crew, never stops the routing
  try { id = key === 'models' ? decodeURIComponent(sub.join('/')) : ''; } catch { id = ''; }
  document.body.dataset.view = key;
  document.body.dataset.page = id === 'add' ? 'add' : id ? 'dossier' : PAGES[key];
  for (const a of $$('.rail .nav')) {
    if (a.dataset.page === key) a.setAttribute('aria-current', 'page');
    else a.removeAttribute('aria-current');
  }
  if (PAGES[key] === 'machine' || PAGES[key] === 'roles') computer();
  // sessions/<id>: that session, open (a call card's Open); one made just now is read first
  if (key === 'sessions' && sub[0]) {
    try { routed = decodeURIComponent(sub.join('/')); } catch { routed = null; }
    if (routed && sheets.some(x => x.id === routed)) { show(routed, true); routed = null; } else if (routed && !loading) loading = load().finally(() => { loading = null; });
  }
  if (key === 'settings') settings.show(sub[0]);
  // workshop/<id>: that project, opened first
  if (key === 'workshop') { let p = ''; try { p = decodeURIComponent(sub.join('/')); } catch { p = ''; } shop.show(p); }
  if (id === 'add') { crew.refresh(); if (!looked) { looked = true; more.search(null); } } else if (key === 'models') { crew.show(id); if (!id) modelList(); else invoke('settings').then(st => { if (st) $('.acts3 .note').textContent = sleepNote(st.sleep_minutes); }).catch(() => {}); }
}
function go(key) {
  if (location.hash !== `#${key}`) location.hash = key;
  route();
}

/* days and times, the way the rows say them */
const dayOf = secs => { const d = new Date(secs * 1000); return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime(); };
function day(secs) {
  const days = Math.round((dayOf(Date.now() / 1000) - dayOf(secs)) / 864e5);
  if (days === 0) return 'Today';
  if (days === 1) return 'Yesterday';
  return date(secs);
}
// "16 December", with the year when it is not this one
function date(secs) {
  const d = new Date(secs * 1000);
  return d.toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: d.getFullYear() === new Date().getFullYear() ? undefined : 'numeric' });
}
const hhmm = secs => new Date(secs * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });

/* a model's crew face; a model the person added that is not in the crew gets the wing */
function face(model) {
  const c = crewOf(model), f = c.small || c.face;
  if (!f) return wing();
  const i = el('i', { className: 'crew' });
  i.style.setProperty('--c', `url("${f}")`);
  return i;
}

// `name`: one of the sheet's pictures, its first when not given
async function picture(s, name = s.files?.[0]) {
  if (!name) return null;
  const k = `${s.id}/${name}`;
  if (!pictures.has(k)) {
    const b64 = await invoke('sheet_file', { id: s.id, name }).catch(() => null);
    pictures.set(k, b64 ? `data:image/png;base64,${b64}` : null);
  }
  return pictures.get(k);
}

/* what a session is: its tile in the list, and the page it opens as */
const TILE = { workshop: 'term', call: 'phone', documents: 'file', page: 'globe', job: 'monitor', picture: 'brush', recording: 'wave', photo: 'img', typed: 'msg', said: 'vol' };
function kindOf(s) {
  const att = s.attached ?? [];
  if (s.kind === 'workshop') return 'workshop';
  if (s.calls?.length) return 'call';
  if (s.kind === 'listen') return 'recording';
  if (s.kind === 'speak') return 'said';
  if (att.some(a => a.kind === 'document')) return 'documents';
  if (att.length) return 'page';
  if (s.steps?.length) return 'job';
  if (s.kind === 'draw') return 'picture';
  if (s.files?.some(f => IMAGE.test(f)) && !s.turns.some(t => t[0] === 'picture')) return 'photo';
  return 'typed';
}
// a drawing talked about afterwards reads as the conversation it became
const pageOf = (s, k = kindOf(s)) => (k === 'picture' && s.turns.length > 2 ? 'typed' : ['documents', 'page'].includes(k) ? 'job' : ['photo', 'said'].includes(k) ? 'typed' : k);
// drawings get FLUX's face
const whoOf = s => (pageOf(s) === 'picture' ? 'flux' : s.calls?.at(-1)?.model || s.model);

/* lengths and times, the way the pages say them */
const secsOf = ms => Math.round(ms / 1000);
const dur = ms => { const t = secsOf(ms), m = Math.floor(t / 60); return m ? `${m} min${t % 60 ? ` ${t % 60} s` : ''}` : `${t} s`; };
const mss = ms => { const t = secsOf(ms); return `${Math.floor(t / 60)}:${String(t % 60).padStart(2, '0')}`; };
// a call's length, from its own or from its turns' times; 0 when neither was kept
const callMs = c => c.ms || Math.max(0, ...c.turns.map(t => (t.at ?? 0) + (t.ms ?? 0)));
const callsMs = s => (s.calls ?? []).reduce((a, c) => a + callMs(c), 0);
const timed = c => c.turns.length > 0 && c.turns.every(t => t.at != null && t.ms != null);
const questions = s => s.turns.filter(t => t[0] === 'user').length;
const count = (n, one, many) => (n === 1 ? one : `${n} ${many}`);
const cap = t => t && t[0].toUpperCase() + t.slice(1);
function used(s) {
  const att = s.attached ?? [], docs = att.filter(a => a.kind === 'document').length, pages = att.length - docs;
  return [docs && count(docs, 'a document', 'documents'), pages && count(pages, 'a page', 'pages')].filter(Boolean).join(' and ');
}

/* one session as a row: the crew face with its kind's tile, the title, who, what and how long, the time */
function row(s) {
  const k = kindOf(s), who = whoOf(s), name = who ? nameOf(who) : '';
  const what = {
    workshop: ['workshop', s.workshop?.name, s.workshop?.ended?.state === 'undone' && 'undone'],
    call: [count(s.calls?.length ?? 0, 'call', 'calls'), callsMs(s) && dur(callsMs(s))],
    documents: [used(s)], page: [`read ${used(s)}`], job: [count(s.steps?.length ?? 0, 'a step', 'steps')],
    picture: ['picture', s.took_ms && `${secsOf(s.took_ms)} s`],
    recording: ['written out', s.recording && mss(s.recording.length_ms)],
    photo: ['a photo'], typed: [count(questions(s), 'a question', 'questions')], said: ['said out loud'],
  }[k];
  const tile = el('span', { className: 'k' }, icl(TILE[k]));
  tile.dataset.kind = k;
  const r = el('div', { className: 'row' }, el('span', { className: 'fb' }, who ? face(who) : wing(), tile),
    el('span', { className: 'what' }, el('span', { className: 't', textContent: s.title || DID[s.kind] }), el('small', { textContent: name ? [name, ...what].filter(Boolean).join(', ') : cap(what.filter(Boolean).join(', ')) })),
    el('time', { textContent: hhmm(s.created) }));
  r.dataset.id = s.id;
  return r;
}

async function load(want, focus = false) {
  focus ||= list.contains(document.activeElement);
  await canRead;
  sheets = await invoke('list_sheets').catch(() => []);
  document.body.dataset.sheets = sheets.length ? 'yes' : 'no';
  const n = String(sheets.length);
  $('.rail [data-page="sessions"] .n').textContent = n;
  $('.sessions-page .count').textContent = `${n}, all on this computer`;
  $('.sessions-page .empty').hidden = sheets.length > 0;
  drawToday();
  drawPictures();
  drawList();
  const asked = sheets.find(s => s.id === routed);
  if (asked) { routed = null; focus = true; }
  const next = asked ?? sheets.find(s => s.id === want) ?? sheets[0];
  if (next) await show(next.id, focus);
  else { body.replaceChildren(); side.replaceChildren(); wide.replaceChildren(); openId = null; }
}

/* Today: what was made today; jobs start from the panel */
function drawToday() {
  const today = sheets.filter(s => day(s.created) === 'Today');
  $('.today .empty').hidden = today.length > 0;
  $('.today-list').replaceChildren(...today.slice(0, 4).map(s => {
    const who = s.model ? nameOf(s.model) : s.kind === 'draw' ? 'Picture' : DID[s.kind] ?? 'Session';
    const b = el('button', { className: 'row', type: 'button' }, s.model ? face(s.model) : ic(KIND[s.kind] ?? 'file'),
      el('span', { className: 'what' }, el('span', { className: 't', textContent: s.title || DID[s.kind] || 'Session' }), el('small', { textContent: `${who}, ${Math.max(1, Math.round(s.took_ms / 1000))} s` })),
      el('time', { textContent: hhmm(s.created) }));
    b.dataset.id = s.id;
    b.addEventListener('click', () => { go('sessions'); show(s.id, true); });
    return el('li', {}, b);
  }));
}

/* Sessions: by day, newest first, filtered by what was said */
const words = s => [s.title, s.prompt, s.text, s.drawn?.prompt, ...s.turns.map(t => t[1]), ...(s.calls ?? []).flatMap(c => c.turns.map(t => t.text)), ...(s.steps ?? []).map(t => t.text), ...(s.attached ?? []).map(a => a.name)].join('\n').toLowerCase();
function drawList() {
  const q = $('#search').value.trim().toLowerCase();
  const shown = q ? sheets.filter(s => words(s).includes(q)) : sheets;
  const days = new Map();  // the calendar day -> its sessions, newest first
  for (const s of shown) days.set(dayOf(s.created), [...(days.get(dayOf(s.created)) ?? []), s]);
  list.replaceChildren(...[...days.values()].map((ss, i) => {
    const g = el('div', { role: 'group' }, el('p', { className: 'day', id: `day-${i}`, textContent: day(ss[0].created) }));
    g.setAttribute('aria-labelledby', `day-${i}`);
    for (const s of ss) {
      const r = row(s);
      r.setAttribute('role', 'option');
      r.tabIndex = -1;
      r.addEventListener('click', () => show(s.id, true));
      g.append(r);
    }
    return g;
  }));
  $('.none').hidden = !(sheets.length && !shown.length);
  mark(false);
}
$('#search').addEventListener('input', () => drawList());

// `focus`: true, or 'quiet' for the keys without a ring (the row picked for the person at load)
function mark(focus) {
  const rows = [...list.querySelectorAll('.row')];
  for (const r of rows) {
    const on = r.dataset.id === openId;
    r.setAttribute('aria-selected', String(on));
    r.tabIndex = on ? 0 : -1;
    if (on && focus) r.focus(focus === 'quiet' ? { focusVisible: false } : undefined);
  }
  // the open one hidden by a search: the list is still reachable by Tab
  if (rows.length && !rows.some(r => r.tabIndex === 0)) rows[0].tabIndex = 0;
}

list.addEventListener('keydown', e => {
  const items = [...list.querySelectorAll('.row')], i = items.findIndex(r => r.dataset.id === openId);
  const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: items.length - 1 }[e.key];
  if (to === undefined || !items[to]) return;
  e.preventDefault();
  show(items[to].dataset.id, true);
});

/* the open session: a page for each kind (typed, call, picture, tool job, recording) */
const portrait = (id, cls) => {
  const f = crewOf(id).face;
  if (!f) return el('i', { className: cls }, wing());
  const i = el('i', { className: cls });
  i.style.setProperty('--c', `url("${f}")`);
  return i;
};
// "the old sheriff": the crew's character, as said after its name
const role = id => { const l = crewOf(id).line.split('.')[0]; return l && l[0].toLowerCase() + l.slice(1); };
const withRole = id => [nameOf(id), role(id)].filter(Boolean).join(', ');
const crewCard = (id, name = nameOf(id)) => el('div', { className: 'crewc' }, portrait(id, 'portrait'), el('div', {}, el('b', { textContent: name }), el('span', { textContent: crewOf(id).line })));
const factList = rows => el('dl', { className: 'facts' }, ...rows.filter(r => r[1]).flatMap(([k, v]) => [el('dt', { textContent: k }), el('dd', { textContent: v })]));
const longWhen = s => `${new Date(s.created * 1000).toLocaleDateString('en-GB', { dateStyle: 'long' })}, ${hhmm(s.created)}`;
// one press at a time: the button is off while its call runs
function act(icon, label, run) {
  const b = el('button', { className: 'tog', type: 'button' }, icl(icon), label);
  b.addEventListener('click', () => {
    b.disabled = true;
    run().catch(e => { side.querySelector('.said')?.remove(); side.append(el('p', { className: 'said', textContent: String(e) })); }).finally(() => { b.disabled = false; });
  });
  return b;
}
const pickUp = (s, how) => () => invoke('pick_up', { id: s.id, how });
// a strand drawn for a line said aloud: the longer the line, the busier the strand
function strand(ms) {
  // two curves at least: one alone is an arch, not a voice
  const n = Math.min(12, Math.max(2, Math.round(ms / 1500)));
  let d = 'M0 10';
  for (let i = 1; i <= n; i++) d += ` Q ${((i - 0.5) * 64) / n} ${i % 2 ? 2 : 18}, ${(i * 64) / n} 10`;
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg'), path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  svg.setAttribute('viewBox', '0 0 64 20');
  svg.setAttribute('aria-hidden', 'true');
  path.setAttribute('d', d);
  svg.append(path);
  return svg;
}
// times along a strip: a label every so often, the end at the right
function ticks(total, at = null) {
  const step = [15, 30, 60, 120, 300, 600, 1800].find(t => (total / 1000) / t <= 6) ?? 3600;
  const marks = at ?? Array.from({ length: Math.ceil(total / 1000 / step) }, (_, i) => i * step * 1000).filter(t => t < total * 0.9);
  const tk = el('div', { className: 'tk' }, ...marks.filter(t => t < total * 0.9).map(t => {
    const sp = el('span', { textContent: mss(t) });
    sp.style.setProperty('--at', `${(100 * t) / total}%`);
    return sp;
  }), el('span', { className: 'end', textContent: mss(total) }));
  return tk;
}

// a conversation as a letter: each question a line at its time, the answers as text, pictures in their place
function letter(s, figure) {
  const turns = [], skip = s.turns[0]?.[0] === 'user' && s.turns[0][1].trim() === s.title ? 1 : 0;
  // asked_at holds the newest questions' times; a sheet from before has none, so its first turn says when it was made
  const asked = s.asked_at ?? [], users = s.turns.filter(t => t[0] === 'user').length;
  let cur = null, k = 0;
  const open = at => { cur = el('div', { className: 'says' }); turns.push(el('div', { className: 'turn' }, el('time', { textContent: at ? hhmm(at) : turns.length ? '' : hhmm(s.created) }), cur)); };
  s.turns.forEach(([r, text], i) => {
    if (r === 'user') open(asked[k++ - (users - asked.length)]);
    else if (!cur) open();
    if (r === 'user') { if (i >= skip) cur.append(el('p', { className: 'q', textContent: text })); }
    else if (r === 'picture') cur.append(figure(s.turns[i - 1]?.[1] ?? '', text));
    else cur.append(el('div', { className: 'a' }, render(text)));
  });
  return turns;
}

async function show(id, focus) {
  const s = sheets.find(x => x.id === id);
  if (!s) return;
  openId = id;
  closeConfirm(false);
  mark(focus);
  const k = kindOf(s), pg = pageOf(s, k), who = whoOf(s), when = `${day(s.created)} ${hhmm(s.created)}`;
  const figure = (alt, name, onload) => {
    const img = el('img', { alt });
    if (onload) img.addEventListener('load', () => onload(img), { once: true });
    picture(s, name).then(src => { if (src && openId === id) img.src = src; });
    return el('figure', { className: 'picture' }, img);
  };
  sheet.dataset.page = pg;
  const h = $('.sheet h3');
  h.textContent = s.title || DID[s.kind];
  h.dataset.t = h.textContent;
  const port = $('.sheet-h .port');
  port.hidden = !(['call', 'recording'].includes(pg) && who);
  if (!port.hidden) port.replaceWith(Object.assign(portrait(who, 'port'), { hidden: false }));
  let meta = '';
  const kids = [], aside = [], strip = [];

  if (pg === 'call') {
    const calls = s.calls, cuts = calls.flatMap(c => c.turns).filter(t => t.said != null).length, len = callsMs(s);
    const at = calls[0].started || s.created;
    meta = `${calls.length === 1 ? 'Call' : `${calls.length} calls`} with ${withRole(who)}. ${[`${day(at)} ${hhmm(at)}`, len && dur(len), cuts && `you cut in ${cuts === 1 ? 'once' : cuts === 2 ? 'twice' : `${cuts} times`}`].filter(Boolean).join(', ')}.`;
    for (const c of calls) {
      const total = callMs(c), they = c.model || who;
      // a call among others says which it is
      if (calls.length > 1) kids.push(el('p', { className: 'callh', textContent: `Call at ${hhmm(c.started)}${total ? `, ${dur(total)}` : ''}` }));
      if (total && timed(c)) {
        const lane = (name, me) => el('div', { className: `lane${me ? ' y' : ''}` }, el('span', { textContent: name }), el('i', {}, ...c.turns.filter(t => (t.who === 'you') === me).map(t => {
          const b = el('b');
          b.style.setProperty('--l', `${(100 * t.at) / total}%`);
          b.style.setProperty('--w', `${(100 * t.ms) / total}%`);
          return b;
        })));
        (calls.length > 1 ? kids : strip).push(el('div', { className: 'rib' }, lane(nameOf(they), false), lane('You', true), ticks(total)));
      }
      kids.push(el('div', { className: 'dlog' }, ...c.turns.map(t => {
        const you = t.who === 'you', cut = t.said != null;
        const p = el('p', { textContent: cut ? t.said : t.text });
        // a cut answer keeps its ghost: what was never said, faint after the mark
        if (cut) p.append(el('span', { className: 'mark' }), ' ', el('span', { className: 'cut', textContent: t.text.startsWith(t.said) ? t.text.slice(t.said.length).trimStart() : '' }));
        const len = el('span', { className: 'len' });
        if (!you && t.ms != null) len.append(strand(t.ms), `${secsOf(t.ms)} s${cut ? ', cut' : ''}`);
        return el('div', { className: `ln${you ? ' you' : ''}` }, el('time', { textContent: t.at != null ? mss(t.at) : '' }),
          you ? el('span', { className: 'tile' }, icl('mic')) : face(they), p, len);
      })));
    }
  } else if (pg === 'picture') {
    // the size is known once the picture is read
    const size = [el('dt', { textContent: 'Size', hidden: true }), el('dd', { hidden: true })];
    const fx = factList([['When', longWhen(s)], ['It took', s.took_ms && [`${secsOf(s.took_ms)} s`, s.drawn && `${s.drawn.steps} steps`].filter(Boolean).join(', ')]]);
    fx.append(...size);
    kids.push(figure(s.prompt, undefined, img => { size[1].textContent = `${img.naturalWidth} by ${img.naturalHeight}`; for (const e of size) e.hidden = false; }));
    if (s.drawn?.prompt && s.drawn.prompt !== s.prompt) aside.push(el('p', { className: 'made' }, el('b', { textContent: 'What FLUX made of your words' }), el('span', { textContent: s.drawn.prompt })));
    aside.push(crewCard('flux', 'Drawn by FLUX'), fx);
    const path = s.drawn?.path;
    if (path) fx.append(el('dt', { textContent: 'Saved in' }), el('dd', { textContent: path.split('/').filter(Boolean).slice(-3).join(', '), title: path }));
    aside.push(el('div', { className: 'row2' }, ...(path ? [act('ext', 'Open', () => invoke('open_picture', { path })), act('folder', 'Show in folder', () => invoke('open_picture', { path, folder: true }))] : []),
      ...(canHere.draw ? [] : [act('brush', 'Draw again', pickUp(s, 'draw-again'))])));
  } else if (pg === 'recording') {
    const r = s.recording, n = s.text.split(/\s+/).filter(Boolean).length;
    meta = `Written out${s.model ? ` by ${withRole(s.model)}` : ''}. ${[when, r && dur(r.length_ms), count(n, 'a word', 'words')].filter(Boolean).join(', ')}.`;
    if (r?.peaks?.length) {
      // the sound as bars, the loudest the full height; a line where each part starts
      const NS = 'http://www.w3.org/2000/svg', W = 840, bars = Math.min(210, r.peaks.length), top = Math.max(1, ...r.peaks);
      const svg = document.createElementNS(NS, 'svg');
      svg.setAttribute('class', 'wave');
      svg.setAttribute('viewBox', `0 0 ${W} 64`);
      svg.setAttribute('preserveAspectRatio', 'none');
      svg.setAttribute('aria-hidden', 'true');
      const rect = (x, y, w, hgt, cls) => { const e = document.createElementNS(NS, 'rect'); for (const [a, v] of Object.entries({ x, y, width: w, height: hgt, class: cls })) e.setAttribute(a, v); svg.append(e); };
      for (let i = 0; i < bars; i++) {
        const from = Math.floor((i * r.peaks.length) / bars), to = Math.max(from + 1, Math.floor(((i + 1) * r.peaks.length) / bars));
        const hgt = Math.max(2, (60 * Math.max(...r.peaks.slice(from, to))) / top);
        rect((i * W) / bars, 32 - hgt / 2, 2, hgt, 'bar');
      }
      for (const p of r.parts) rect((W * p.at_ms) / r.length_ms, 0, 1.5, 64, 'tick');
      strip.push(el('div', { className: 'sound' }, svg, ticks(r.length_ms, r.parts.map(p => p.at_ms))));
    }
    const parts = r?.parts?.length ? r.parts.map(p => [mss(p.at_ms), p.text]) : [['', s.text]];
    kids.push(...parts.map(([t, text]) => el('div', { className: 'para' }, el('time', { textContent: t }), el('p', { textContent: text }))));
    aside.push(factList([['File', r ? `${s.title}, ${(r.bytes / 2 ** 20).toFixed(1)} MB` : s.title], ['Length', r && dur(r.length_ms)], ['Written out in', s.took_ms && `${secsOf(s.took_ms)} s`], ['When', longWhen(s)]]),
      el('div', { className: 'row2' }, act('msg', 'Ask about it', pickUp(s, 'ask-about'))));
  } else if (pg === 'job') {
    meta = `${nameOf(s.model)} ${k === 'job' ? 'did the job' : `read ${used(s)}`}. ${[when, s.took_ms && `${secsOf(s.took_ms)} s`].filter(Boolean).join(', ')}.`;
    const TOOL = { doc: 'file', globe: 'globe', monitor: 'monitor', eye: 'eye', read: 'scan', think: 'bulb', write: 'pen', load: 'cpu' };
    kids.push(el('ol', { className: 'trail' }, ...(s.steps ?? []).map(t => el('li', { className: `st${t.failed ? ' fail' : ''}` },
      el('span', { className: 'tile' }, icl(t.failed ? 'x' : TOOL[t.tool] ?? 'check')), el('span', { className: 't', textContent: t.text }),
      el('time', { textContent: t.failed ? '' : `${(t.ms / 1000).toFixed(1)} s` })))), ...letter(s, figure));
    aside.push(el('div', { className: 'used' }, el('h4', { textContent: 'Used' }), ...(s.attached ?? []).map(a => el('div', { className: 'doc' },
      el('span', { className: 'tile' }, icl(a.kind === 'page' ? 'globe' : 'file')), el('div', {}, el('b', { textContent: a.name }), el('small', { textContent: a.kind === 'page' ? a.from : count(a.pages, 'a page', 'pages') }))))));
    if (s.model) aside.push(crewCard(s.model));
  } else if (pg === 'workshop') {
    const w = s.workshop ?? {}, steps = s.steps ?? [];
    meta = `${nameOf(s.model)} worked in ${w.name}, ${modeLabel(w.mode)}. ${[when, s.took_ms && dur(s.took_ms), count(steps.length, 'a step', 'steps')].filter(Boolean).join(', ')}.`;
    const trail = el('ol', { className: 'trail' }, ...steps.slice(0, STEPS).map(t => shopStep(s, t)));
    if (steps.length > STEPS) trail.append(el('li', { className: 'st', textContent: `and ${steps.length - STEPS} more steps` }));
    kids.push(trail);
    aside.push(...shopAside(s, w, kids));
    if (s.model) aside.push(crewCard(s.model));
  } else if (s.kind === 'speak') {
    meta = `Said out loud. ${when}.`;
    kids.push(el('p', { className: 'a', textContent: s.prompt }));
    aside.push(factList([['When', longWhen(s)], ['It took', s.took_ms && `${secsOf(s.took_ms)} s`]]));
  } else {
    const n = questions(s);
    meta = `${s.model ? `Typed with ${withRole(s.model)}` : 'Typed'}. ${when}, ${count(n, 'a question', 'questions')}.`;
    // a photo asked about heads the letter
    if (k === 'photo') kids.push(figure(s.title, s.files.find(f => IMAGE.test(f))));
    kids.push(...letter(s, figure));
    if (s.model) aside.push(crewCard(s.model));
    aside.push(factList([['When', longWhen(s)], ['Questions', String(n)], ['The last answer took', s.took_ms && `${secsOf(s.took_ms)} s`]]),
      el('div', { className: 'row2' }, act('again', 'Go on', pickUp(s, 'go-on'))));
  }
  $('.sheet .meta').textContent = meta;
  wide.replaceChildren(...strip);
  body.replaceChildren(...kids);
  side.replaceChildren(...aside);
  // a picture's Delete sits under its actions; the others keep it in the head
  if (pg === 'picture') side.append(el('div', { className: 'row2' }, del)); else $('.sheet-h').append(del);
  sheet.scrollTop = 0;
}

/* Redo works on the workshop's open project: it opens this one first, found by its id.
   What that would end (another project's shell or unsaved edit, this one's shell) is
   said first, and the person goes on only by Redo anyway. */
async function redoJob(s, w) {
  side.querySelector('.redo-ask')?.remove();
  const r = (await invoke('workshop_projects'))?.projects?.find(x => x.id === w.project_id);
  if (!r) throw GONE;
  const now = await invoke('workshop_view').catch(() => null);
  const other = now && now.id !== r.id;
  const warn = [];
  if (other) warn.push(`${now.name} is open in the workshop. Redo opens ${r.name} there instead.`);
  if (other && now.shell) warn.push(`Your shell in ${now.name} stops, and whatever runs in it ends.`);
  if (shop.unsaved()) warn.push('What you typed in the pinned file and did not save is lost.');
  if (!other && now?.shell) warn.push(SHELL_STOPS);
  const run = async () => {
    await invoke('workshop_open', { path: r.path });
    // only a shell the person was told about may be stopped; one started since makes the backend say so
    await invoke('workshop_redo', { job: w.job, shell: !other && !!now?.shell });
    await load(s.id);
  };
  if (!warn.length) return run();
  const anyway = act('again', 'Redo anyway', async () => { box.remove(); await run(); });
  anyway.className = 'b-btn b-secondary';
  const cancel = el('button', { type: 'button', className: 'b-btn b-quiet' }, 'Cancel');
  const box = el('div', { className: 'redo-ask' }, ...warn.map(t => el('p', { className: 'warn', textContent: t })), el('div', { className: 'row2' }, anyway, cancel));
  cancel.addEventListener('click', () => box.remove());
  side.querySelector('.col2')?.after(box);
  anyway.focus();
}

/* a workshop job's page (s16 G): each step, an edit folding out to its diff in the code face */
const STEPS = 300, LEFT = 5;
const modeLabel = m => MODES[m]?.[1] ?? 'A mode this Wilco does not know';
const GONE = 'This project is no longer in the workshop. Open its folder there, then Redo again.';
const SHELL_STOPS = 'Your shell in the terminal stops first, and whatever runs in it ends.';
function shopStep(s, t) {
  const li = el('li', { className: `st${t.failed ? ' fail' : ''}` }, el('span', { className: 'tile' }, icl(t.failed ? 'x' : t.tool === 'ask' ? 'shield' : t.tool)));
  const time = el('time', { textContent: t.failed || !t.ms ? '' : `${(t.ms / 1000).toFixed(1)} s` });
  if (!t.file) li.append(el('span', { className: 't', textContent: t.text }), time);
  else {
    const fold = el('button', { type: 'button', className: 't fold' }, t.text, icl('chev'));
    fold.setAttribute('aria-expanded', 'false');
    let box = null;
    fold.addEventListener('click', async () => {
      const open = fold.getAttribute('aria-expanded') !== 'true';
      fold.setAttribute('aria-expanded', String(open));
      if (box) { box.hidden = !open; return; }
      box = el('div', { className: 'dfx' });
      li.append(box);
      const b = await invoke('sheet_file', { id: s.id, name: t.file }).catch(() => null);
      box.append(...diffBox(b));
    });
    li.append(fold, time);
  }
  if (t.note) li.append(el('p', { className: 'ok', textContent: t.note }));
  return li;
}
function diffBox(b64) {
  if (!b64) return [el('p', { className: 'said', textContent: 'This change could not be read.' })];
  const text = new TextDecoder().decode(Uint8Array.from(atob(b64), c => c.charCodeAt(0)));
  const path = (/^\+\+\+ b\/(.*)$/m.exec(text) ?? /^--- a\/(.*)$/m.exec(text))?.[1] ?? '';
  const rows = diffRows(text), nos = rows.filter(r => !r.gap).map(r => r.no);
  // a reduce, not a spread: a diff can have more lines than a call takes arguments
  const lo = nos.reduce((a, n) => Math.min(a, n), Infinity), hi = nos.reduce((a, n) => Math.max(a, n), -Infinity);
  const where = !nos.length ? '' : lo === hi ? `line ${lo}` : `lines ${lo} to ${hi}`;
  return [el('div', { className: 'ph' }, icl('fcode'), el('b', { textContent: path }), el('span', { textContent: where })), el('div', { className: 'code' }, ...codeRows(rows, langOf(path)))];
}
// how it ended, the facts, and what can be done from here; `kids`: the steps, for the log to give way to
function shopAside(s, w, kids) {
  const e = w.ended, out = [];
  const end = { committed: ['commit', `Committed ${e?.hash}`, e?.message], undone: ['undo', 'Undone'], kept: ['check', 'Kept'] }[e?.state];
  if (end) out.push(el('div', { className: 'endst' }, el('span', { className: 'tile' }, icl(end[0])), el('div', {}, el('b', { textContent: end[1] }), ...(end[2] ? [el('span', { textContent: end[2] })] : []))));
  const files = w.files ?? [], n = files.length + (w.more_files ?? 0), sum = k => files.reduce((a, f) => a + f[k], 0);
  const asked = { 0: 'never asked', 1: 'asked once', 2: 'asked twice' }[w.asked] ?? `asked ${w.asked} times`;
  const log = s.files?.includes('commands.log'), left = w.left_out ?? [];
  out.push(factList([['Project', w.project], ['Mode', `${modeLabel(w.mode)}, ${asked}`], ['Files', n ? `${n} changed, +${sum('added')} −${sum('removed')}` : 'None changed'],
    ['Commands', w.commands ? `${w.commands}${log ? ', the full log on disk' : ''}` : 'None'], ['Tests', w.tests],
    ['Left out', [...left.slice(0, LEFT), left.length > LEFT && `and ${left.length - LEFT} more`].filter(Boolean).join(' ')]]));
  const acts = [];
  if (w.project_id) acts.push(act('max', 'Open in the workshop', async () => go(`workshop/${encodeURIComponent(w.project_id)}`)));
  if (log) {
    const b = act('term', 'Command log', async () => {
      if (b.getAttribute('aria-pressed') === 'true') { body.replaceChildren(...kids); b.setAttribute('aria-pressed', 'false'); return; }
      const text = await invoke('workshop_log', { id: s.id });
      if (openId !== s.id) return;
      side.querySelector('.said')?.remove();
      body.replaceChildren(el('pre', { className: 'log' }, ansi(text).frag));
      b.setAttribute('aria-pressed', 'true');
    });
    b.setAttribute('aria-pressed', 'false');
    acts.push(b);
  }
  if (e?.state === 'undone') acts.push(act('again', 'Redo this job', () => redoJob(s, w)));
  // the house buttons: the way back to the project first, the rest quiet
  acts.forEach((b, i) => { b.className = `b-btn ${i || !w.project_id ? 'b-quiet' : 'b-secondary'}`; });
  if (acts.length) out.push(el('div', { className: 'col2' }, ...acts));
  return out;
}

$('#copy').addEventListener('click', () => {
  const s = sheets.find(x => x.id === openId);
  const text = s.calls?.length ? s.calls.flatMap(c => c.turns.map(t => t.said ?? t.text)) : s.turns.length ? s.turns.filter(t => t[0] !== 'picture').map(t => t[1]) : [s.text || s.prompt];
  navigator.clipboard.writeText(text.join('\n\n')).catch(() => {});
});

/* deleting: asked first, inside the page */
const del = $('#delete');
function closeConfirm(refocus) {
  confirmBox.hidden = true;
  del.hidden = false;
  if (refocus) del.focus();
}
del.addEventListener('click', () => {
  del.hidden = true;
  $('#confirm-q').textContent = 'Delete this session? It is gone for good.';
  confirmBox.hidden = false;
  $('#keep').focus();
});
$('#keep').addEventListener('click', () => closeConfirm(true));
confirmBox.addEventListener('keydown', e => { if (e.key === 'Escape') { e.preventDefault(); closeConfirm(true); } });
$('#yes').addEventListener('click', async () => {
  const i = sheets.findIndex(s => s.id === openId);
  try {
    await invoke('delete_sheet', { id: openId });
  } catch (e) {
    $('#confirm-q').textContent = `It could not be deleted: ${e}`;
    return;
  }
  for (const k of pictures.keys()) if (k.startsWith(`${openId}/`)) pictures.delete(k);
  const after = sheets[i + 1] ?? sheets[i - 1];
  await load(after?.id);
  (list.querySelector('[aria-selected="true"]') ?? $('#search')).focus();
});

/* Pictures: what Wilco drew, and the photos asked about; one tile per picture */
let showing = 'all';
function drawPictures() {
  const all = sheets.flatMap(s => {
    const from = s.kind === 'draw' ? 'drew' : s.kind === 'ask' ? 'asked' : null;
    return from ? (s.files || []).filter(f => IMAGE.test(f)).map(name => ({ s, name, from })) : [];
  });
  const n = String(all.length);
  $('.rail [data-page="pictures"] .n').textContent = n;
  $('.pictures-page .count').textContent = `${n}, all on this computer`;
  const shown = all.filter(t => showing === 'all' || t.from === showing);
  $('.pictures-page .empty').hidden = shown.length > 0;
  $('.pictures-page .empty').textContent = all.length ? 'No pictures here. Try All.' : EMPTY;
  $('.strip').replaceChildren(...all.slice(0, 4).map(({ s, name }) => {
    const frame = el('button', { className: 'pic', type: 'button', title: s.title });
    picture(s, name).then(src => { if (src) frame.append(el('img', { alt: s.title, src })); });
    frame.addEventListener('click', () => { go('sessions'); show(s.id, true); });
    return frame;
  }));
  $('.pics').replaceChildren(...shown.map(({ s, name }) => {
    const frame = el('i');
    // the picture goes in once it is read: a file that cannot be read leaves a quiet tile, never a broken image
    picture(s, name).then(src => { if (src) frame.append(el('img', { alt: s.title, src })); });
    const d = day(s.created);
    const meta = el('span', {}, s.model ? `${short(s.model)}, ${/^(Today|Yesterday)$/.test(d) ? d.toLowerCase() : d}` : d);
    if (s.model) meta.prepend(face(s.model));
    const b = el('button', { className: 'pic-t', type: 'button' }, frame, el('b', { textContent: s.title || DID[s.kind] }), meta);
    b.addEventListener('click', () => { go('sessions'); show(s.id, true); });
    return b;
  }));
}
for (const b of $$('.pictures-page .seg button')) b.addEventListener('click', () => {
  showing = b.dataset.show;
  for (const x of $$('.pictures-page .seg button')) x.setAttribute('aria-pressed', String(x === b));
  drawPictures();
});

/* This computer */
const plain = name => name.replace(/\((R|TM)\)/g, '').replace(/\s+/g, ' ').trim();
function fitBar(canvas, part) {
  const r = canvas.getBoundingClientRect(), d = devicePixelRatio || 1;
  canvas.width = r.width * d; canvas.height = r.height * d;
  const x = canvas.getContext('2d'); x.scale(d, d);
  const w = r.width, h = r.height, ink = getComputedStyle(document.documentElement).getPropertyValue('--color-pen').trim();
  x.fillStyle = ink; x.fillRect(0, 4, w * part, h - 8);
  x.strokeStyle = ink; x.lineWidth = 0.8;
  x.save(); x.beginPath(); x.rect(w * part, 4, w - w * part, h - 8); x.clip();
  for (let i = w * part - 6; i < w; i += 4) { x.beginPath(); x.moveTo(i, h - 4); x.lineTo(i + 6, 4); x.stroke(); }
  x.restore();
  x.strokeRect(0.5, 4.5, w - 1, h - 9);
}
const say = t => { for (const s of $$('.roles-page .said, .settings-page .said')) s.textContent = t; };
const tell = e => say(String(e));
const SAID = { Waiting: 'Getting the voice ready', Speaking: 'Speaking a short sample', Done: '' };
const board = setupBoard({
  list: $('#board-app'), invoke, Channel, tell,
  onChange: () => computer(),
  onSaid: ev => say(SAID[ev.kind] ?? ev.text),
  look: { face: id => (id ? face(id) : wing()), name: nameOf },
});
// what a model can do, from the jobs it could be chosen for
const CAN = { talk: 'Answers', 'talk-spoken': 'Answers', quick: 'Answers', 'talk-careful': 'Answers', work: 'Answers', see: 'Reads pictures', listen: 'Writes down speech', 'voice-to-voice': 'Hears and answers aloud' };
const INPUT = { image: 'Reads pictures', audio: 'Hears sound' };
async function computer() {
  board.refresh();
  const [m, models] = await Promise.all([invoke('this_computer'), invoke('models').catch(() => [])]);
  board.models(models);
  const vram = Math.max(0, ...m.cards.map(c => c.vram));
  const card = m.cards.find(c => c.vram === vram) ?? m.cards[0];
  const { gpu_c, cpu_c } = m.heat ?? {}, p = m.power ?? {};
  const cpu = plain(m.cpu), cpuShort = /i[3579]-\w+|Ryzen \d \w+|Core Ultra \d \w+/i.exec(cpu)?.[0] ?? cpu;
  const gpuName = card ? plain(card.name).replace(/ (Laptop|Mobile) GPU$|^NVIDIA GeForce /, '') : '';
  const plugged = p.plugged == null ? '' : p.plugged ? 'Plugged in.' : 'On battery.';
  $('.machine .sub').textContent = [
    vram ? `${gpuName}, ${gb(vram)} GB.` : 'No graphics card found.', `${gb(m.ram)} GB of memory, ${cpuShort}.`, plugged,
  ].filter(Boolean).join(' ');
  // heat and power: each line only when the computer reports it
  const pair = (k, v) => v && el('div', { className: 'pair' }, k, el('span', { textContent: v }));
  const profile = p.profile && p.profile[0].toUpperCase() + p.profile.slice(1);
  const power = (p.plugged ? ['Plugged in', profile] : [p.plugged === false ? 'On battery' : null, p.battery == null ? null : `${p.battery}%`, profile]).filter(Boolean).join(', ');
  $('.vitals .in').replaceChildren(...[
    pair('Processor', `${m.threads} threads`), pair('Processor temperature', cpu_c != null && `${cpu_c} °C`), pair('Graphics card temperature', gpu_c != null && `${gpu_c} °C`), pair('Power', power),
  ].filter(Boolean));
}
const shop = setupWorkshop({ root: $('.workshop-page'), invoke, Channel });
const settings = setupSettings({ invoke, onVoice: () => voices() });
/* Settings, Voice: the read-aloud voice's speakers; a row is a radio that picks it, the round button plays a sample */
let voice = null, playing = null;  // the choice being listed, the speaker whose sample plays
async function voices() {
  const r = (await invoke('roles').catch(() => null))?.roles?.find(x => x.role === 'voice');
  const v = r?.choices.find(c => c.id === r.current);
  voice = v && { ...v, mine: r.speaker || v.default_speaker };
  drawVoices();
}
function drawVoices() {
  const v = voice;
  $('.voice-list').replaceChildren(...(v?.speakers ?? []).map(sp => {
    const on = sp === v.mine, [name, ...rest] = speakerName(sp).split(', ');
    const live = sp === playing;
    const pl = el('button', { className: `pl${live ? ' on' : ''}`, type: 'button', title: live ? 'Stop' : 'Play a sample', ariaLabel: `${live ? 'Stop' : 'Play a sample of'} ${name}` }, live ? ic('stop') : icl('play'));
    pl.addEventListener('click', e => {
      e.stopPropagation();
      if (live) { playing = null; drawVoices(); return invoke('stop_speaking').catch(tell); }
      playing = sp;
      const ch = new Channel();
      ch.onmessage = ev => {
        say(SAID[ev.kind] ?? ev.text);
        if (playing !== sp) return;
        if (['Done', 'Failed'].includes(ev.kind)) { playing = null; drawVoices(); }
      };
      drawVoices();
      invoke('hear_voice', { id: v.id, speaker: sp, on: ch }).catch(e => { playing = null; drawVoices(); tell(e); });
    });
    const pick = async () => { if (on) return; await invoke('use_voice', { id: v.id, speaker: sp }).catch(tell); voices(); };
    const li = el('li', { className: 'vr', role: 'radio', tabIndex: 0, ariaChecked: String(on) }, on ? ic('check') : el('span'),
      el('span', {}, el('b', { textContent: name }), el('small', { textContent: rest.join(', ') })), pl);
    li.addEventListener('click', pick);
    li.addEventListener('keydown', e => { if (e.target === li && [' ', 'Enter'].includes(e.key)) { e.preventDefault(); pick(); } });
    return li;
  }));
  $('.voice-none').hidden = !!v?.speakers?.length;
}
/* Models, List: every model on disk in a plain table, and the ones taken off the list */
async function modelList() {
  const [m, models, r, hidden] = await Promise.all([invoke('this_computer'), invoke('models').catch(() => []), invoke('roles').catch(() => null), invoke('hidden_models').catch(() => [])]);
  const vram = Math.max(0, ...m.cards.map(c => c.vram));
  // shortcut: fit counts the model's files only, not its context memory
  const rows = models.map(x => {
    const part = vram ? Math.min(1, vram / x.size) : 0;
    const note = !vram ? 'Runs on the processor'
      : part >= 1 ? 'Fits on the graphics card, fast'
      : x.size <= vram + m.ram ? 'Part on the graphics card, the rest in memory, slower'
      : 'Too big for this computer';
    const can = new Set([
      ...(r?.roles || []).filter(j => j.choices.some(c => c.id === x.id)).map(j => CAN[j.role]).filter(Boolean),
      ...x.inputs.map(i => INPUT[i]).filter(Boolean),
    ]);
    const used = x.roles.map(j => NAME[j]).filter(Boolean);
    const bar = el('canvas', { ariaHidden: 'true' });
    const off = el('button', { className: 'act', type: 'button', textContent: 'Remove from list' });
    // a job uses it: the app would refuse, so the button says which job instead
    if (used.length) Object.assign(off, { disabled: true, title: `Used for ${used.join(', ')}. Choose another model for that job first.` });
    off.addEventListener('click', () => listModel(x.id, false, off));
    const fit = el('td', {}, bar, el('small', { className: 'note', textContent: note }));
    return [el('tr', {}, el('td', { textContent: x.id }), el('td', { className: 'n', textContent: `${gb(x.size)} GB` }),
      el('td', { className: 'can', textContent: [...can].join(', ') }), el('td', { className: 'used', textContent: used.join(', ') }), fit, el('td', {}, off)), bar, part];
  });
  const tbody = $('.models tbody');
  tbody.replaceChildren(...rows.map(x => x[0]));
  if (!rows.length) tbody.append(el('tr', {}, el('td', { colSpan: 6, className: 'note', textContent: 'The models are listed once the engine is ready.' })));
  rows.forEach(([, bar, part]) => fitBar(bar, part));
  $('.off-list').hidden = !hidden.length;
  $('.off-list ul').replaceChildren(...hidden.map(id => {
    const back = el('button', { className: 'act', type: 'button', textContent: 'Put back' });
    back.addEventListener('click', () => listModel(id, true, back));
    return el('li', {}, el('span', { textContent: id }), back);
  }));
}
/* off the list, or back on it: the engine starts again with the change, and the list is read once it is back */
async function listModel(id, listed, button) {
  button.disabled = true;
  try {
    await invoke('list_model', { id, listed });
  } catch (e) {
    button.disabled = false;
    return crew.tell(e);
  }
  if (!listed && document.body.dataset.page === 'dossier') go('models');
  crew.tell(listed ? `Putting ${id} back. The engine is starting again with it.` : `Taking ${id} off the list; its files stay. The engine is starting again without it.`);
  await afterRestart(invoke);
  crew.refresh();
  await modelList();
}
const crew = setupCrew({ root: $('.stage'), invoke, Channel, remove: (id, b) => listModel(id, false, b), look: (id, from) => lookEdit.open(id, from) });
const lookEdit = setupLookEdit({ root: $('.stage'), invoke, onSaved: () => crew.refresh() });
// the fit bars are drawn to the table's size, so once it shows
$('.crew-page header [data-show="list"]').addEventListener('click', () => modelList());
// a search result already on disk is aboard; a repo "Qwen3.6-4B-GGUF" names files "qwen3.6-4b-Q4_K_M…"
const aboard = name => crew.models().some(m => m.id.toLowerCase().startsWith(name.toLowerCase()));
const more = setupMore({ list: $('.more'), form: $('.add-page .find'), invoke, Channel, onAdded: () => crew.refresh(), aboard, fitLine: (size, word) => crew.fitLine(size, word) });
// "/" goes to the page's search
document.addEventListener('keydown', e => {
  if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey || e.target.closest('input, textarea, [contenteditable]')) return;
  const box = { crew: '#crew-search', add: '#find' }[document.body.dataset.page];
  if (!box) return;
  e.preventDefault();
  $(box).focus();
});
let looked = false;

/* what is running now, and the memory used and free: pushed by the app as it changes */
let now = null;
/* who is aboard: a chip per running thing with its face, crew name, red while it loads, and its one button */
function drawAboard(keep) {
  const list = $('#running-app'), things = (now?.running || []).filter(keep);
  list.replaceChildren(...things.map(t => {
    const model = t.kind === 'model', name = model ? nameOf(t.id) : t.name;
    const li = el('li', { className: 'run', title: `${model ? t.id : t.name}: ${t.text}` }, model ? face(t.id) : wing(), el('span', { className: 'name', textContent: name }));
    li.dataset.state = t.state;
    if (t.progress != null) li.append(el('span', { className: 'live', textContent: `${t.state} ${Math.round(t.progress * 100)}%` }));
    // a failure or a stop is read; the rest is only glanced at
    if (['Failed', 'Stalled', 'Stopped'].includes(t.state)) li.append(el('span', { className: 'meta', textContent: t.text }));
    if (t.act) { const b = button(t.act, { invoke, Channel, tell }); b.className = 'b-btn b-secondary'; li.append(b); }
    return li;
  }));
  if (!things.length && !now?.running?.length) list.append(el('li', { className: 'run quiet', textContent: now ? 'Nothing is running. Models load when they are asked.' : 'Finding out what is running…' }));
}
/* the holds from the live picture; the crew's file sizes stand in for a loading model's bytes */
const holds = () => holdsOf(now, { sizeOf: id => crew.models().find(m => m.id === id)?.size, nameOf });
const holdCtx = { invoke, Channel, tell, face };
/* Today's Aboard: the cargo hold (s14 B), a row per thing in memory with its one button; with nothing loading,
   the free room on the first hold names what would fit */
const fitsIn = (free, list) => list.filter(m => m.size > 0 && m.size <= free).map(m => nameOf(m.id));
function drawCrewToday(hs) {
  const freeWords = h => {
    if (h !== hs[0]) return '';
    const names = fitsIn(h.free, crew.models().filter(m => !(now?.running || []).some(t => t.id === m.id))).slice(0, 2);
    return names.length ? `room for ${names.join(' or ')}` : '';
  };
  $('.aboard').replaceChildren(...hs.map(h => drawHold(h, { ...holdCtx, freeWords })));
}
/* This computer: a gauge per memory (s14 C), the hold's rows under it; what holds no memory keeps its chip below */
function drawGauges(hs) {
  const box = $('.machine .gauges');
  const none = now?.memory && now.memory.gpu_total == null ? [el('p', { className: 'none', textContent: 'No graphics card found. Memory only.' })] : [];
  box.replaceChildren(...none, ...hs.map(h => el('div', { className: 'gw' }, el('h3', { textContent: h.name }), drawGauge(h), drawHold(h, holdCtx))));
}
function drawRunning() {
  const hs = holds(), held = new Set(hs.flatMap(h => h.things.map(x => x.t)));
  drawAboard(t => !held.has(t) && !(t.kind === 'model' && ['Loading', 'Waking'].includes(t.state)));
  board.now(now);
  drawGauges(hs);
  drawCrewToday(hs);
}
drawRunning();
/* the rail's foot and Today's summary: the memory models fill, and what the machine is doing */
const f1 = b => ((b ?? 0) / GB).toFixed(1);
function drawMachine() {
  const m = now?.memory;
  const card = m?.gpu_total != null;
  const [label, used, total] = card ? ['Graphics card', m.gpu_used, m.gpu_total] : ['Memory', m?.ram_used, m?.ram_total];
  const models = (now?.running || []).filter(t => t.kind === 'model');
  const ours = models.reduce((a, t) => a + ((card ? t.gpu : t.ram) || 0), 0);
  $('.rail .gpu').textContent = total ? `${label}, ${f1(used)} of ${f1(total)} GB` : '';
  for (const m of $$('.meter')) m.hidden = !total;
  if (total) {
    for (const m of $$('.meter .other')) m.style.setProperty('width', `${(100 * Math.max(0, (used ?? 0) - ours)) / total}%`);
    for (const m of $$('.meter .ours')) m.style.setProperty('width', `${(100 * ours) / total}%`);
  }
  const n = models.length;
  $('.today .summary').hidden = !total;
  $('.today .summary a').textContent = `${label} ${f1(used)} of ${f1(total)} GB, ${n ? `${n} model${n === 1 ? '' : 's'}` : 'no models'} in memory`;
  $('.rail .doing-now').textContent = now?.line?.text ?? '';
  $('.app').classList.toggle('live', now?.line?.level === 'work');
}
// the Models count in the rail, and who fits the free room on Today
const counted = () => crew.refresh().then(() => { $('.rail [data-page="models"] .n').textContent = String(crew.models().length); drawMachine(); drawRunning(); });
counted();
watchNow(invoke, Channel, n => { now = n; drawRunning(); drawMachine(); crew.now(n); settings.now(n); });

// the keys start in the list; opened from the panel, on the page it asked for
route();
window.addEventListener('hashchange', route);
loading ??= load(undefined, 'quiet').finally(() => { loading = null; });
// the panel keeps making sheets while this window waits behind others;
// one load at a time, and never under a question being asked
window.addEventListener('focus', () => {
  crew.looks();
  if (loading || !confirmBox.hidden) return;
  loading = load(openId).finally(() => { loading = null; });
});
