// The header's two popovers: the crew that answers (grouped by job, each with a face)
// and the machine (card and memory, heat, power, what is running). Names and ids
// come from disk and the internet: text only.
import { ic } from './look/icons.js';
import { wing } from './look/wing.js';
import { crewOf } from './look/crew.js';
import { el, short, mb, pct, drawRunning, holdsOf, drawHold } from './now.js';

const JOBS = ['talk', 'talk-spoken', 'quick', 'talk-careful', 'see'];
// the short word beside a model's name
const WORD = { talk: 'Answers', 'talk-spoken': 'Answers aloud', quick: 'Quick', 'talk-careful': 'Careful', see: 'Sees pictures' };

// "Fits on the graphics card, fast" read as the plain word a person glances at
const fitWord = f => /too big/i.test(f) ? 'Too big' : /processor/i.test(f) ? 'On the processor' : /part|split/i.test(f) ? 'Split with memory' : /graphics card/i.test(f) ? 'On the card' : f;

/* a round portrait, or the wing when the crew does not know the model */
function face(id) {
  const f = crewOf(id).small;
  if (!f) return wing();
  const i = el('img', 'face');
  i.src = f;
  i.alt = '';
  return i;
}

/* one popover under a header button: opens, closes, one at a time, Esc and a click away close it */
function popover({ button, pop, onOpen }) {
  const close = () => { if (pop.hidden) return false; pop.hidden = true; button.setAttribute('aria-expanded', 'false'); return true; };
  const open = () => {
    for (const p of document.querySelectorAll('.pop')) if (p !== pop) p.dispatchEvent(new Event('close'));
    pop.hidden = false;
    button.setAttribute('aria-expanded', 'true');
    onOpen();
  };
  pop.addEventListener('close', close);
  button.setAttribute('aria-expanded', 'false');
  button.addEventListener('click', () => (pop.hidden ? open() : close()));
  addEventListener('mousedown', e => { if (!pop.hidden && !pop.contains(e.target) && !button.contains(e.target)) close(); });
  return { open, close };
}

const nameOf = id => crewOf(id).name || short(id);

/* a model's facts as one quiet line: "Sees pictures, uses tools, 16 languages" */
export function factLine(f) {
  if (!f) return '';
  const l = f.languages || [];
  const said = [f.sees && 'sees pictures', f.hears && 'hears', f.speaks && 'speaks', f.tools && 'uses tools',
    l.length > 2 ? `${l.length} languages` : l.join(' and ')].filter(Boolean).join(', ');
  return said.charAt(0).toUpperCase() + said.slice(1);
}

/* the picker is the crew: who is aboard (in memory, loading) and who sleeps, a button on every row */
export function setupPick({ button, invoke, tell, onChange = () => {} }) {
  const pop = document.querySelector('.pick-pop');
  let data = [], now = null, allBusy = false;
  const busy = new Set();

  // run a thing's command; its button stays disabled until the call ends, failures are told
  const run = (key, a) => {
    busy.add(key);
    draw();
    return invoke(a.cmd, ['load', 'unload'].includes(a.cmd) ? { id: key } : undefined).catch(tell).finally(() => { busy.delete(key); draw(); onChange(); });
  };

  // the job models, each with the jobs it is chosen for
  function jobModels() {
    const by = new Map();
    for (const r of data.filter(r => JOBS.includes(r.role))) {
      for (const c of r.choices) {
        const m = by.get(c.id) || { c, roles: [] };
        m.roles.push(r.role);
        by.set(c.id, m);
      }
    }
    return by;
  }

  // one line of words for a thing in memory
  function where(t) {
    const [g, r] = [t.gpu || 0, t.ram || 0];
    return g && r ? `Split with memory, ${mb(g + r)}` : g ? `On the card, ${mb(g)}` : r ? `In memory, ${mb(r)}` : 'In memory';
  }

  /* a row: the portrait and words (a button when a click can make it answer), and the one button of the thing */
  function row({ id, name, line, red, kind, act, icon, label, role, answers, facts }) {
    const nm = el('b', null, name);
    if (answers) nm.append(el('i', 'tag', 'Answers'));
    const n = el('span', 'n');
    n.append(nm, el('span', red ? 'r' : null, line));
    const f = factLine(facts);
    if (f) n.append(el('span', 'f', f));
    const who = el(role ? 'button' : 'div', 'opt');
    who.dataset.id = id;
    who.title = id;
    who.append(face(id), n);
    if (role) {
      who.type = 'button';
      who.setAttribute('aria-pressed', String(!!answers));
      // a click on the row makes it answer, as today (talk, else its first job)
      who.addEventListener('click', () => {
        api.close();
        invoke('use_for', { role, id }).then(onChange, e => { onChange(); tell(e); });
      });
    }
    const r = el('div', 'mrow');
    r.dataset.state = kind;
    r.append(who);
    if (act) {
      const tog = el('button', `tog ${kind}`);
      tog.type = 'button';
      tog.dataset.id = id;
      tog.dataset.cmd = act.cmd;
      tog.disabled = busy.has(id) || allBusy;
      tog.append(ic(icon), label);
      tog.addEventListener('click', () => run(id, act));
      r.append(tog);
    }
    return r;
  }

  function rows() {
    const jobs = jobModels();
    const talk = data.find(r => r.role === 'talk')?.current;
    const aboard = [], asleep = [];
    const seen = new Set();
    for (const t of now?.running || []) {
      const model = t.kind === 'model';
      const job = model && jobs.get(t.id);
      const role = job && (job.roles.includes('talk') ? 'talk' : job.roles[0]);
      const base = { id: t.id, name: model ? nameOf(t.id) : t.name, role, answers: t.id === talk, act: t.act, facts: job && job.c.facts };
      if (job && t.state === 'Asleep') {
        // its memory is let go: it sleeps, Load wakes it
        seen.add(t.id);
        asleep.push({ ...base, kind: 'asleep', line: [WORD[role], mb(job.c.size), fitWord(job.c.fit)].join(', '), act: { cmd: 'load' }, icon: 'download', label: 'Load' });
        continue;
      }
      if (model) seen.add(t.id);
      const r = { ...base, kind: 'loaded', icon: 'power', label: t.act?.label, line: t.text };
      if (model && t.state === 'Ready') r.line = base.answers ? where(t) : [WORD[role], where(t)].filter(Boolean).join(', ');
      else if (model && /^(Loading|Waking)$/.test(t.state)) Object.assign(r, { kind: 'loading', line: `${t.state === 'Waking' ? 'Waking' : 'Loading'}, ${pct(t.progress)}`, red: true, icon: 'x', label: 'Stop' });
      else if (model && t.state === 'Unloading') Object.assign(r, { kind: 'leaving', line: 'Leaving memory', act: null });
      else if (model && t.state === 'Failed') Object.assign(r, { kind: 'failed', line: 'Could not load', red: true, icon: 'again', label: 'Try again' });
      else if (!model) Object.assign(r, { icon: t.act?.cmd === 'unload' ? 'power' : 'x' });
      aboard.push(r);
    }
    for (const [id, { c, roles }] of jobs) {
      if (seen.has(id)) continue;
      const role = roles.includes('talk') ? 'talk' : roles[0];
      asleep.push({ id, name: nameOf(id), role, answers: id === talk, facts: c.facts, kind: 'asleep', line: [WORD[roles[0]], mb(c.size), fitWord(c.fit)].join(', '), act: { cmd: 'load' }, icon: 'download', label: 'Load' });
    }
    return { aboard, asleep };
  }

  // the holds' headings and thin lines: the crew is the picker's rows
  function meter() {
    const sizes = new Map(data.flatMap(r => r.choices).map(c => [c.id, c.size]));
    const holds = holdsOf(now, { sizeOf: id => sizes.get(id), nameOf });
    const box = el('div', 'meter');
    if (holds.length && now.memory.gpu_total == null) box.append(el('p', 'none', 'No graphics card found'));
    box.append(...holds.map(h => drawHold(h, {}, { rows: false })));
    return holds.length ? [box] : [];
  }

  function draw() {
    const { aboard, asleep } = rows();
    const group = (label, g) => (g.length ? [el('p', 'g', label), ...g.map(row)] : []);
    // only models in memory, and only those the backend lets go of now
    const leaving = aboard.filter(r => r.kind === 'loaded' && r.act?.cmd === 'unload');
    const all = el('button', 'b-btn b-quiet unload-all');
    all.type = 'button';
    all.disabled = !leaving.length || allBusy;
    all.append(ic('power'), 'Unload all');
    all.addEventListener('click', async () => {
      allBusy = true;
      draw();
      for (const r of leaving) await run(r.id, r.act);
      allBusy = false;
      draw();
    });
    const more = el('button', 'b-btn b-quiet to-models');
    more.type = 'button';
    more.append('All models', ic('arrow'));
    more.addEventListener('click', () => { api.close(); invoke('open_sheets', { view: 'models' }).catch(tell); });
    const foot = el('div', 'foot');
    foot.append(all, more);
    pop.replaceChildren(...meter(), ...group('Aboard', aboard), ...group('Asleep', asleep), el('hr'), foot);
  }

  async function refresh() {
    data = (await invoke('roles').catch(() => null))?.roles || [];
    draw();
  }
  /* the question's language, when the model that answers does not list it: a plain note under
     the question, and the model here that lists it, to use from now on */
  async function language(text, role, after) {
    after.parentElement.querySelector(':scope > .lang')?.remove();
    const c = await invoke('language_check', { text, role }).catch(() => null);
    // a newer question took its place while the check ran
    if (!c || after.textContent !== text) return;
    const p = el('p', 'lang'), say = el('span', null, `${nameOf(c.model)} does not list ${c.language}${c.offer ? '.' : ', and no other model here does.'}`);
    p.append(say);
    if (c.offer) {
      const b = el('button', 'b-btn b-quiet', `Use ${nameOf(c.offer)} instead`);
      b.type = 'button';
      // the job the backend checked: the note and the offer are for the same one
      b.addEventListener('click', () => invoke('use_for', { role: c.role ?? role, id: c.offer }).then(() => {
        say.textContent = `${nameOf(c.offer)} answers from now on.`;
        b.remove();
        onChange();
      }, tell));
      p.append(b);
    }
    after.parentElement.querySelector(':scope > .lang')?.remove();
    after.after(p);
  }
  const api = { ...popover({ button, pop, onOpen: refresh }), refresh, language, now(n) { now = n; if (!pop.hidden) draw(); } };
  return api;
}

export function setupMachine({ button, invoke, Channel, tell, onJobs }) {
  const pop = document.querySelector('.machine-pop');
  let now = null, computer = null, sizes = new Map();
  const link = (cls, icon, text, on) => {
    const b = el('button', `b-btn b-quiet ${cls}`);
    b.type = 'button';
    b.append(ic(icon), text);
    b.addEventListener('click', () => { api.close(); on(); });
    return b;
  };

  function draw() {
    const m = now?.memory, h = computer?.heat, w = computer?.power;
    const kids = [];
    const ctx = { invoke, Channel, tell, face };
    if (m && m.gpu_total == null) kids.push(el('p', 'meter none', 'No graphics card found'));
    const holds = holdsOf(now, { sizeOf: id => sizes.get(id), nameOf });
    kids.push(...holds.map(h => drawHold(h, ctx)));
    // heat and power: only what the computer reported
    const said = [h?.cpu_c != null && `Processor ${Math.round(h.cpu_c)} °C`, h?.gpu_c != null && `Graphics card ${Math.round(h.gpu_c)} °C`,
      w?.plugged != null && [w.plugged ? 'Plugged in' : w.battery != null ? `On battery, ${Math.round(w.battery)}%` : 'On battery', w.profile].filter(Boolean).join(', ')].filter(Boolean);
    if (said.length) kids.push(el('p', 'x', said.join('. ') + '.'));
    // what holds no memory (asleep, the voice, a download) keeps its one button under the holds
    const inHold = new Set(holds.flatMap(h => h.things.map(x => x.t)));
    const rest = (now?.running || []).filter(t => !inHold.has(t) && !(t.kind === 'model' && /^(Loading|Waking)$/.test(t.state)));
    const list = el('ul', 'running');
    drawRunning(list, { ...now, running: rest }, { invoke, Channel, tell, face, icons: true });
    const jobs = el('button', 'b-btn b-quiet');
    jobs.id = 'jobs';
    jobs.type = 'button';
    jobs.append(ic('boxes'), 'Jobs');
    jobs.addEventListener('click', () => { api.close(); onJobs(); });
    const foot = el('div', 'foot');
    foot.append(
      link('to-computer', 'cpu', 'This computer', () => invoke('open_sheets', { view: 'computer' }).catch(tell)),
      link('to-models', 'boxes', 'Models', () => invoke('open_sheets', { view: 'models' }).catch(tell)), jobs);
    pop.replaceChildren(...kids, ...(rest.length ? [el('hr'), el('p', 'g', 'Asleep'), list] : []), el('hr'), foot);
  }
  // heat and power are not in the live picture: ask the computer each time the popover opens
  const onOpen = () => {
    draw();
    invoke('this_computer').then(c => { computer = c; if (!pop.hidden) draw(); }, () => {});
    // the file sizes stand in for a loading model's bytes
    invoke('models').then(ms => { sizes = new Map((ms || []).map(x => [x.id, x.size])); if (!pop.hidden) draw(); }, () => {});
  };
  const api = { ...popover({ button, pop, onOpen }), now(n) { now = n; if (!pop.hidden) draw(); } };
  return api;
}
