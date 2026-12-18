// The board: one line per job, the model doing it, what that model is doing
// now and its size; a line opens a chooser of the models that can do the job.
// Shared by the dropdown's Models view and the full app's This computer.
// Names from disk and the internet go on the page as text.
import { el, short, button as fixButton } from './now.js';
import { ic, tip } from './look/icons.js';

export const NAME = {
  talk: 'Answers what you type',
  'talk-spoken': 'Answers when you talk',
  quick: 'Quick',
  'talk-careful': 'Careful',
  work: 'Jobs with tools',
  see: 'Reads pictures',
  listen: 'Writes down speech',
  voice: 'Reads aloud',
  'voice-to-voice': 'Hears and answers aloud',
};
const KOKORO_LANG = { a: 'American', b: 'British', e: 'Spanish', f: 'French', h: 'Hindi', i: 'Italian', j: 'Japanese', p: 'Brazilian', z: 'Chinese' };
const LANG = { en: 'English', fr: 'French', de: 'German', es: 'Spanish', it: 'Italian', pt: 'Portuguese', hi: 'Hindi', te: 'Telugu', ko: 'Korean', zh: 'Chinese', ja: 'Japanese' };
const SEX = { f: 'woman', m: 'man' };
const title = s => s.split(/[_\s]+/).map(w => w.charAt(0).toUpperCase() + w.slice(1)).join(' ');

export const size = b => (b < 2 ** 30 ? `${Math.max(1, Math.round(b / 2 ** 20))} MB` : `${(b / 2 ** 30).toFixed(1)} GB`);

/* a speaker's name as people say it: "af_heart" is "Heart, American woman" */
export function speakerName(s) {
  let m = /^([abefhijpz])([fm])_([a-z]+)$/.exec(s);
  if (m) return `${title(m[3])}, ${KOKORO_LANG[m[1]]} ${SEX[m[2]]}`;
  m = /^([A-Za-z]+)_([a-z]{2})(?:-([a-z]+))?_([FM])_\d+$/i.exec(s);
  if (m) return `${m[1]}, ${m[3] || LANG[m[2]] || m[2]} ${SEX[m[4].toLowerCase()]}`;
  return title(s);
}

const btn = (cls, label, on) => {
  const b = el('button', cls, label);
  b.type = 'button';
  b.addEventListener('click', on);
  return b;
};
const pct = p => `${Math.round((p || 0) * 100)}%`;

/* a running thing's state as the board says it: [data-state, words] */
// the jobs that answer through the app, one answering model at a time
const ANSWERS = new Set(['talk', 'talk-spoken', 'quick', 'talk-careful', 'work', 'see']);
const RUN = { Ready: ['in-memory', 'in memory'], Asleep: ['asleep', 'asleep'], Unloading: ['unloading', 'unloading'], Failed: ['failed', 'could not load'], Starting: ['loading', 'starting'] };

/* fills `list` with the board; `onChange` runs after a choice counts, `onSaid` hears Hear it */
// `look`: the full app's crew faces ({ face(id) -> node, name(id) }); the panel leaves it off
// `icons` (the panel): its word buttons are icons, the words a label on hover and focus
export function setupBoard({ list, invoke, Channel, tell, onChange = () => {}, onSaid = () => {}, look = null, icons = false }) {
  let data = { roles: [], tried: [] }, rows = [], now = null, open = null, copying = null, stale = false;
  const ctx = { invoke, Channel, tell, icons };
  // a word button, or in the panel an icon with the word as its label
  const say = (cls, icon, words, on) => {
    if (!icons) return btn(cls, words, on);
    const b = btn(`${cls} ib`, null, on);
    b.append(ic(icon));
    tip(b, words, '', 'end');
    return b;
  };

  /* what a model is doing now: the app's live picture, else the engine's list */
  function stateOf(role, id) {
    if (!id) return ['none', ''];
    const t = now?.running?.find(x => (role === 'voice' ? x.kind === 'voice' : x.kind === 'model' && x.id === id));
    if (t?.state === 'Loading' || t?.state === 'Waking') return ['loading', `${t.state === 'Waking' ? 'waking' : 'loading'} ${pct(t.progress)}`];
    if (t && RUN[t.state]) return RUN[t.state];
    if (now?.running || role === 'voice') return ['not-loaded', 'not loaded'];
    const st = rows.find(m => m.id === id)?.state;
    if (st?.kind === 'Loaded') return RUN.Ready;
    if (st?.kind === 'Loading') return ['loading', `loading ${pct(st.progress)}`];
    return ['not-loaded', 'not loaded'];
  }

  /* where a choice runs, then whether it fits in what is free right now. For an
     answering job the app lets the other answering models step off first (the
     speech model stays), so what they hold counts as free too. */
  function fitsNow(c, role) {
    const running = now?.running || [];
    if (running.some(t => t.kind === 'model' && t.id === c.id && t.state === 'Ready')) return 'In memory now';
    const m = now?.memory;
    if (!m || /too big/i.test(c.fit)) return '';
    const listen = data.roles.find(r => r.role === 'listen')?.current;
    const off = ANSWERS.has(role) ? running.filter(t => t.kind === 'model' && t.id !== c.id && t.id !== listen && (t.gpu || t.ram)) : [];
    const fits = (card, ram) => {
      if (m.gpu_total != null && !/processor/i.test(c.fit)) {
        if (c.size <= card) return 'Fits in free graphics memory now';
        if (c.size <= card + ram) return 'Fits now, part in memory';
        return '';
      }
      return c.size <= ram ? 'Fits in free memory now' : '';
    };
    const card = Math.max(0, (m.gpu_total ?? 0) - (m.gpu_used ?? 0)), ram = Math.max(0, m.ram_total - m.ram_used);
    const sum = k => off.reduce((a, t) => a + t[k], 0);
    return fits(card, ram) || (off.length && fits(card + sum('gpu'), ram + sum('ram')) && `Fits now, in place of ${off.map(t => short(t.id)).join(' and ')}`) || 'Unload something first';
  }

  // refused: the line goes back first, then it says why
  const change = (p, keep) => p.then(() => { onChange(); return refresh(keep); }, e => refresh(keep).then(() => tell(e)));

  function pick(r, c) {
    // instant: the line shows the pick while the app saves it; a refusal puts it back
    data = { ...data, roles: data.roles.map(x => (x === r ? { ...r, current: c.id, speaker: null } : x)) };
    open = null;
    draw(r.role);
    change(r.role === 'voice' ? invoke('use_voice', { id: c.id, speaker: null }) : invoke('use_for', { role: r.role, id: c.id }), r.role);
  }

  function voiceExtras(r, li) {
    const v = r.choices.find(c => c.id === r.current);
    if (v && v.speakers.length > 1) {
      const id = `speaker-${list.id || 'board'}`;
      const label = el('label', 'speaker-label', 'Speaker');
      label.htmlFor = id;
      const sel = el('select', 'speaker');
      sel.id = id;
      for (const s of v.speakers) {
        const o = el('option', null, speakerName(s));
        o.value = s;
        o.selected = s === (r.speaker || v.default_speaker);
        sel.append(o);
      }
      sel.addEventListener('change', () => change(invoke('use_voice', { id: v.id, speaker: sel.value })));
      const line = el('div', 'speaker-line');
      line.append(label, sel, say('act hear', 'vol', 'Hear it', () => {
        const on = new Channel();
        on.onmessage = onSaid;
        invoke('hear_voice', { id: v.id, speaker: sel.value, on }).catch(tell);
      }));
      li.append(line);
    } else if (v) {
      const line = el('div', 'speaker-line');
      line.append(say('act hear', 'vol', 'Hear it', () => {
        const on = new Channel();
        on.onmessage = onSaid;
        invoke('hear_voice', { id: v.id, speaker: r.speaker || null, on }).catch(tell);
      }));
      li.append(line);
    }
    if (data.tried.length) {
      li.append(el('p', 'meta tried-title', 'Voices you tried on this computer. Use copies one into your models folder; the original stays.'));
      const ul = el('ul', 'tried');
      for (const t of data.tried) {
        const row = el('li', 'option-row');
        row.dataset.id = t.id;
        const b = say('act', 'download', copying === t.id ? 'Copying…' : `Use, ${size(t.size)}`, () => {
          copying = t.id;
          draw();
          change(invoke('copy_voice', { id: t.id })).finally(() => { copying = null; draw(); });
        });
        b.disabled = !!copying;
        row.append(el('span', 'name', t.folder), b);
        ul.append(row);
      }
      li.append(ul);
    }
  }

  function chooser(r, li) {
    const ul = el('ul', 'options');
    ul.setAttribute('aria-label', `Models for ${NAME[r.role] || r.role}`);
    for (const c of r.choices) {
      const b = btn('option', null, () => pick(r, c));
      b.dataset.id = c.id;
      b.setAttribute('aria-pressed', String(c.id === r.current));
      const bits = [c.fit, fitsNow(c, r.role)];
      if (c.speakers.length > 1) bits.push(`${c.speakers.length} speakers`);
      b.append(el('span', 'name', r.role === 'voice' ? c.folder : c.id), el('span', 'size', size(c.size)), el('span', 'meta', bits.filter(Boolean).join('. ')));
      const item = el('li');
      item.append(b);
      ul.append(item);
    }
    if (!r.choices.length) ul.append(el('li', 'meta', 'Nothing on this computer can do this yet. Get more in the full app.'));
    li.append(ul);
    if (r.role === 'voice') voiceExtras(r, li);
  }

  function gap(li, m) {
    li.dataset.state = 'missing';
    li.querySelector('.state').lastChild.textContent = 'missing';
    const g = el('div', 'gap');
    g.append(el('span', 'gap-text', m.text));
    if (m.fix) g.append(fixButton(m.fix, ctx));
    li.append(g);
  }

  function line(r, talk) {
    const li = el('li', 'job');
    li.dataset.role = r.role;
    // Answers when you talk uses the typed one's model until one is chosen
    const id = r.current ?? (r.role === 'talk-spoken' ? talk?.current : null);
    const c = (r.role === 'talk-spoken' && !r.current ? talk : r)?.choices.find(x => x.id === id);
    const [state, words] = stateOf(r.role, id);
    const using = now?.using?.find(u => u.role === r.role);
    li.dataset.state = state;
    if (using) li.dataset.using = using.doing;
    let name = r.role === 'voice' && c ? (look?.name(c.id) || short(c.folder)) : id ? (look?.name(id) ?? short(id)) : 'none chosen';
    let full = r.role === 'voice' && c ? (r.speaker ? `${c.folder}, ${speakerName(r.speaker)}` : c.folder) : id || 'None chosen';
    if (r.role === 'talk-spoken' && !r.current) { name = 'same as typed'; full = `The same as typed questions${id ? `: ${id}` : ''}`; }
    const top = btn('job-line', null, () => {
      open = open === r.role ? null : r.role;
      draw();
      const mine = list.querySelector(`.job[data-role="${r.role}"]`);
      if (open) { mine.scrollIntoView({ block: 'nearest' }); (mine.querySelector('.option[aria-pressed="true"]') || mine.querySelector('.option'))?.focus(); }
    });
    top.setAttribute('aria-expanded', String(open === r.role));
    const model = el('span', 'model', name);
    model.title = full;
    const st = el('span', 'state');
    st.append(el('span', 'dot'), el('span', 'words', using ? `in use: ${using.doing}` : words));
    if (look) {
      const nm = el('span', 'nm');
      nm.append(el('b', 'job-name', NAME[r.role] || r.role));
      if (c?.fit) nm.append(el('span', 'why', c.fit));
      const pick = el('span', 'picker');
      const slot = (cls = 'face') => { const f = el('span', cls); f.append(look.face(id)); return f; };
      pick.append(slot('pf'), model, ic('chev'));
      top.append(slot(), nm, pick, st, el('span', 'size', c ? size(c.size) : ''));
      // the other models that could do it; the ones asleep are dimmed
      const alts = r.choices.filter(x => x.id !== id).slice(0, 6);
      {
        const row = el('span', 'alts');
        for (const a of alts) {
          const f = look.face(a.id), awake = now?.running?.some(t => t.id === a.id && t.state === 'Ready');
          f.setAttribute('role', 'img');
          f.removeAttribute('aria-hidden');
          f.setAttribute('aria-label', look.name(a.id));
          f.title = look.name(a.id);
          if (!awake) f.classList.add('sleepy');
          row.append(f);
        }
        top.append(row);
      }
    } else top.append(el('span', 'job-name', NAME[r.role] || r.role), model, st, el('span', 'size', c ? size(c.size) : ''));
    top.setAttribute('aria-label', `${NAME[r.role] || r.role}: ${full}, ${using ? `in use, ${using.doing}` : words || 'nothing chosen'}. Change`);
    li.append(top);
    const m = now?.missing?.find(x => x.job === NAME[r.role] || (r.role === 'talk' && x.job === 'Answers what you type'));
    if (m) gap(li, m);
    if (open === r.role) chooser(r, li);
    return li;
  }

  /* a missing job with no line of its own, such as drawing: a line just for it, last */
  function extra(m) {
    const li = el('li', 'job');
    li.dataset.role = m.job === 'Draws pictures' ? 'draw' : m.job;
    const top = el('div', 'job-line');
    const st = el('span', 'state');
    st.append(el('span', 'dot'), el('span', 'words', ''));
    top.append(el('span', 'job-name', m.job), el('span', 'model', ''), st, el('span', 'size', ''));
    li.append(top);
    gap(li, m);
    return li;
  }

  /* `focus`: the job whose line takes the keys; else the keys stay where they were */
  function draw(focus) {
    const talk = data.roles.find(r => r.role === 'talk');
    const lines = data.roles.map(r => line(r, talk));
    const named = new Set(data.roles.map(r => NAME[r.role]));
    // "Answers what you type" is always a line; the rest of the missing jobs come after
    for (const m of now?.missing || []) if (!named.has(m.job)) lines.push(extra(m));
    const a = list.contains(document.activeElement) ? document.activeElement : null;
    const was = a && { role: a.closest('.job')?.dataset.role, option: a.classList.contains('option') ? a.dataset.id : null, sel: extraKey(a) };
    list.replaceChildren(...lines);
    stale = false;
    const job = list.querySelector(`.job[data-role="${CSS.escape(focus || was?.role || '')}"]`);
    if (!job || (!focus && !was)) return;
    const back = !focus && ((was.option && [...job.querySelectorAll('.option')].find(o => o.dataset.id === was.option)) || (was.sel && job.querySelector(was.sel)));
    (back || job.querySelector('.job-line'))?.focus();
  }

  /* the voice's speaker, Hear it and a tried voice's Use, found again after a redraw */
  function extraKey(a) {
    if (a.matches('select.speaker')) return 'select.speaker';
    if (a.matches('.hear')) return '.hear';
    const row = a.closest('.option-row');
    return row ? `.option-row[data-id="${CSS.escape(row.dataset.id)}"] button` : null;
  }
  // a picture of the machine waits while the voice's controls are in use: a redraw would close an open list
  const busyHere = () => !!document.activeElement?.closest?.('.speaker-line, .tried') && list.contains(document.activeElement);
  list.addEventListener('focusout', e => {
    if (stale && !(e.relatedTarget && e.relatedTarget.closest?.('.speaker-line, .tried') && list.contains(e.relatedTarget))) setTimeout(() => { if (stale && !busyHere()) draw(); });
  });

  async function refresh(focus) {
    try { data = await invoke('roles') || { roles: [], tried: [] }; } catch (e) { tell(e); }
    draw(focus);
  }

  /* arrows move between the jobs, and between the models in an open chooser */
  list.addEventListener('keydown', e => {
    const go = { ArrowDown: 1, ArrowUp: -1, Home: -Infinity, End: Infinity }[e.key];
    if (go === undefined) return;
    const inChooser = e.target.classList.contains('option');
    const items = inChooser ? [...e.target.closest('.options').querySelectorAll('.option')] : [...list.querySelectorAll('button.job-line')];
    const i = items.indexOf(e.target);
    if (i < 0) return;
    e.preventDefault();
    items[Math.max(0, Math.min(items.length - 1, i + go))]?.focus();
  });

  return {
    refresh,
    /* the app's live picture: states, what is in use, what is missing, the memory free */
    now(n) { now = n; if (busyHere()) stale = true; else draw(); },
    /* the engine's own list, for states before the first picture */
    models(m) { rows = m; draw(); },
    focus() { list.querySelector('button.job-line')?.focus(); },
    /* Esc: an open chooser closes, and its line keeps the keys; false when none is open */
    close() {
      if (!open) return false;
      const role = open;
      open = null;
      draw(role);
      return true;
    },
  };
}
