// The Workshop page (s16 E): the projects, the task box with the mode and the internet
// switch, and Start. With a project open it shows the work view instead (s16 A): its
// files and code panes live in shop-code.js, its terminal in shop-term.js, the crew's column
// in shop-talk.js, all fed by the open project's watch channel; the header holds the mode,
// the internet, Stop and Extend.
// Names, paths, last jobs and errors come from disk or the backend: text only.
import { icl } from './icons.js';
import { nameOf } from './crew.js';
import { crewOf } from '../look/crew.js';
import { wing } from '../look/wing.js';
import { setupCode } from './shop-code.js';
import { setupTerm } from './shop-term.js';
import { setupTalk } from './shop-talk.js';

const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); e.append(...kids); return e; };
// the mode's words, as wilco-core's Mode::label and Mode::line say them (a Rust test keeps them the same)
export const MODES = {
  everything: ['hand', 'Ask for everything', 'Asks before every edit and every command.'],
  risky: ['shield', 'Ask for risky', 'Edits and tests run on their own. Asks before deleting many files, installing, rewriting history, or touching .env and git hooks.'],
  free: ['box', 'Free in the sandbox', 'Runs everything in the sandbox on its own. Asks only for the internet.'],
};
const NET_OFF = "Off. Your own machine's services stay out of reach either way.";
const NET_ON = "On for this job. Your own machine's services stay out of reach.";
const NO_GIT = 'Not a git folder yet. Starting a job sets one up, so it can be undone.';
const MOVED = 'Another project was opened meanwhile. Pick the one to work in again.';
const STOP_FIRST = 'Stop the job first.';
// Extend gives a model command 10 more minutes (the backend's EXTEND)
const LIMIT = 600;

/* "Today 14:10", "Yesterday", "12 Dec", with the year when it is not this one */
function when(secs) {
  const d = new Date(secs * 1000), t = new Date();
  const day = x => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((day(t) - day(d)) / 864e5);
  if (days === 0) return `Today ${d.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' })}`;
  if (days === 1) return 'Yesterday';
  return d.toLocaleDateString('en-GB', { day: 'numeric', month: 'short', year: d.getFullYear() === t.getFullYear() ? undefined : 'numeric' });
}

function face(model) {
  const f = crewOf(model).small;
  if (!f) return wing();
  const i = el('i', { className: 'crew' });
  i.style.setProperty('--c', `url("${f}")`);
  return i;
}

export function setupWorkshop({ root, invoke, Channel }) {
  const $ = s => root.querySelector(s);
  const said = $('.start .said'), cols = $('.cols2'), jobc = $('.jobc'), list = $('.projects'), muted = $('header .muted');
  let rows = [], chosen = null, mode = 'risky', internet = false, starting = false;
  // the project the work view shows, and the one to go back to from the start view
  let shown = null, left = null;

  const files = el('section', { className: 'pane files' }), codep = el('section', { className: 'pane codep' }), termp = el('section', { className: 'pane term' });
  const talkp = el('section', { className: 'pane cv' });
  talkp.setAttribute('aria-label', 'The crew');
  $('.work').append(files, codep, termp, talkp);
  const code = setupCode({ tree: files, view: codep, invoke });
  // the commands that change the project say which one the page shows: never another opened meanwhile
  const term = setupTerm({ box: termp, invoke, project: () => shown?.id });
  const talk = setupTalk({ col: talkp, invoke, Channel, see: path => code.diff(path), project: () => shown?.id });
  // the header: in the work view the project (and the way back to the projects), in the start view the way back to the work
  const projName = el('b'), projBranch = el('span', { className: 'br' });
  const proj = el('button', { type: 'button', className: 'proj b-btn b-quiet' }, icl('folder'), projName, projBranch, icl('chev'));
  proj.setAttribute('aria-label', 'Switch project');
  proj.title = 'Switch project';
  const back = el('button', { type: 'button', className: 'back b-btn b-quiet' });
  // the work view's header (s16 A): the mode, the internet, Stop or New job, and Extend near a command's limit
  const hsegs = Object.entries(MODES).map(([k, [i, label]]) => {
    const b = el('button', { type: 'button' }, icl(i), label);
    b.dataset.mode = k;
    b.addEventListener('click', () => setMode(k));
    return b;
  });
  const hseg = el('div', { className: 'seg hseg', role: 'group' }, ...hsegs);
  hseg.setAttribute('aria-label', 'What the crew asks you first');
  const hsw = el('button', { type: 'button', className: 'sw', role: 'switch' });
  hsw.setAttribute('aria-label', 'Internet');
  const hnet = el('span', { className: 'hnet' }, icl('globe'), 'Internet');
  const stopB = el('button', { type: 'button', className: 'stop b-btn b-stop' }, el('span', { className: 'sq' }), 'Stop');
  const extB = el('button', { type: 'button', className: 'extend b-btn b-secondary' }, icl('plus'), 'Give it 10 more minutes');
  const newB = el('button', { type: 'button', className: 'newjob b-btn b-secondary' }, icl('plus'), 'New job');
  muted.after(proj, back, el('span', { className: 'grow' }), hseg, el('span', { className: 'vsep' }), hnet, extB, stopB, newB);
  // where nothing keeps commands in (Windows), one line under the header says every command asks
  const nosb = el('p', { className: 'nosandbox', role: 'note', hidden: true });
  muted.closest('header').after(nosb);
  back.hidden = true;
  // the open project's internet, whether its job runs, and when its model command is stopped
  let netOn = false, running = false, until = null, ticker = 0;

  // the job card's pieces are made once; a click changes them in place, so the keys stay where they are
  const task = el('textarea', { placeholder: 'Say what to do', rows: 4, spellcheck: true });
  task.setAttribute('aria-label', 'What to do');
  const chip = el('div', { className: 'r3' });
  const segs = Object.entries(MODES).map(([k, [i, label]]) => {
    const b = el('button', { type: 'button' }, icl(i), label);
    b.dataset.mode = k;
    b.addEventListener('click', () => setMode(k));
    return b;
  });
  const seg = el('div', { className: 'seg', role: 'group' }, ...segs);
  seg.setAttribute('aria-label', 'What the crew asks you first');
  const modeLine = el('p');
  const sw = el('button', { type: 'button', className: 'sw', role: 'switch' });
  sw.setAttribute('aria-labelledby', 'net-l');
  sw.addEventListener('click', () => { internet = !internet; drawNet(); });
  const net = el('span', { className: 'net' }, icl('globe'), el('span', { id: 'net-l', textContent: 'Internet for this job' }));
  const netLine = el('p');
  const netrow = el('div', { className: 'netrow' }, net, netLine);
  const who = el('div', { className: 'who2' });
  const go = el('button', { type: 'button', className: 'b-btn b-primary' }, icl('play'), 'Start');
  go.addEventListener('click', start);
  jobc.append(el('div', { className: 'field3' }, task, chip), el('div', { className: 'mode' }, seg, modeLine), netrow, who);

  // the work view's line is the terminal's
  const tell = e => { if (root.dataset.view === 'work') term.say(e); else said.textContent = e ? String(e) : ''; };
  const ready = () => !!(chosen && chosen.who && task.value.trim());

  function drawRows() {
    list.replaceChildren(...rows.map(r => {
      const line = r.git ? `${[r.path, r.language].filter(Boolean).join(', ')}.${r.last_job ? ` Last job: ${r.last_job}` : ''}` : NO_GIT;
      const b = el('button', { type: 'button', className: 'pr' },
        el('span', { className: 'tile' }, icl('folder')),
        el('span', { className: 'nm' }, el('b', { textContent: r.name }), el('small', { textContent: line })),
        el('span', { className: 'rt' }, el('time', { textContent: when(r.last_used) }), el('span', { className: 'pg', textContent: MODES[r.mode]?.[1] ?? '' })));
      b.setAttribute('aria-pressed', String(r.id === chosen?.id));
      b.addEventListener('click', () => pick(invoke('workshop_open', { path: r.path })));
      return b;
    }));
  }

  function drawMode() {
    for (const b of [...segs, ...hsegs]) b.setAttribute('aria-pressed', String(b.dataset.mode === mode));
    modeLine.textContent = MODES[mode][2];
    talk.mode(mode);
  }
  function drawNet() {
    sw.setAttribute('aria-checked', String(internet));
    netLine.textContent = chosen?.internet_why || (internet ? NET_ON : NET_OFF);
  }
  function drawStart() {
    go.disabled = starting;
    if (ready() && !go.isConnected) who.append(go);
    if (!ready()) go.remove();
  }
  // what depends on the chosen project: the chip, the internet row, who does the work
  function drawChosen() {
    chip.replaceChildren(...(chosen ? [el('span', { className: 'chip' }, icl('folder'), chosen.name)] : []));
    netrow.hidden = who.hidden = !chosen;
    if (chosen?.internet_why) sw.remove(); else net.append(sw);
    drawNet();
    who.replaceChildren(...(chosen?.who
      ? [face(chosen.who), el('span', {}, el('b', { textContent: nameOf(chosen.who) }), ' does the work, from Roles')]
      : [el('span', {}, 'No model does the work yet. Pick one in ', el('a', { href: '#roles', textContent: 'Roles' }), '.')]),
    el('span', { className: 'grow' }));
    drawStart();
    drawRows();
  }

  async function setMode(k) {
    mode = k;
    drawMode();
    // the mode is kept with the open project, and a running job asks by it from its next call
    if (!chosen && root.dataset.view !== 'work') return;
    try { await invoke('workshop_mode', { mode: k }); } catch (e) { return tell(e); }
    refresh();
  }

  async function refresh() {
    let r;
    try { r = await invoke('workshop_projects'); } catch (e) { return tell(e); }
    // without the sandbox no job can run: the start area is only that line
    if (r?.sandbox_why) return cols.replaceChildren(el('p', { className: 'why', textContent: r.sandbox_why }));
    rows = r?.projects ?? [];
    drawRows();
  }

  // a project opened (picked, chosen with Open a folder or made new) becomes the task's project
  async function pick(opening) {
    tell('');
    try { chosen = await opening; } catch (e) { tell(e); return false; }
    if (!chosen) return false;
    left = null;
    back.hidden = true;
    mode = chosen.mode;
    internet = chosen.internet;
    drawMode();
    drawChosen();
    refresh();
    return true;
  }

  async function start() {
    if (starting) return;
    tell('');
    starting = true;
    drawStart();
    try {
      // the panel's /code or another window may have opened another project meanwhile
      const open = await invoke('workshop_view');
      if (open?.id !== chosen.id) {
        chosen = null;
        drawChosen();
        return tell(MOVED);
      }
      // everything the job shows comes through the watch; the start's own channel stays quiet
      code.load(open);
      adopt(open);
      await watch();
      await invoke('workshop_start', { task: task.value.trim(), mode, internet, on: new Channel() });
      netOn = internet;
      running = true;
      drawHnet();
      drawLive();
    } catch (e) {
      return tell(e);
    } finally {
      starting = false;
      drawStart();
    }
    task.value = '';
    work(chosen);
  }

  // one channel for the page's life, registered with each project it shows (the backend keeps it once)
  const ch = new Channel();
  ch.onmessage = p => { code.onPiece(p); term.onPiece(p); talk.onPiece(p); onLive(p); };
  const watch = () => invoke('workshop_watch', { on: ch }).catch(tell);

  function work(v) {
    shown = v;
    left = null;
    back.hidden = true;
    root.dataset.view = 'work';
    projName.textContent = v.name;
    projBranch.replaceChildren(...(v.branch ? [icl('branch'), v.branch] : []));
  }
  function enter(v) {
    code.load(v);
    adopt(v);
    mode = v.mode;
    drawMode();
    watch();
    work(v);
  }

  // ---- the header's live parts ----
  function drawHnet() {
    hsw.setAttribute('aria-checked', String(netOn));
    term.net(netOn);
  }
  function drawLive() {
    const near = running && until != null && until - Date.now() <= 60e3;
    // a focused button about to hide hands the keys on first
    if (!running && stopB === document.activeElement) { newB.hidden = false; newB.focus(); }
    if (!near && extB === document.activeElement) (running ? stopB : newB).focus();
    stopB.hidden = !running;
    newB.hidden = running;
    extB.hidden = !near;
  }
  function setUntil(secs) {
    clearInterval(ticker);
    until = secs == null ? null : Date.now() + secs * 1000;
    if (until != null) ticker = setInterval(drawLive, 1000);
    drawLive();
  }
  // the terminal and the header from a project's view: also what a page coming back catches up on
  function adopt(v) {
    term.load(v.terminal, { who: v.job?.model || v.who, waiting: v.job?.running && v.job?.waiting });
    talk.load(v.job);
    netOn = !!v.internet;
    nosb.textContent = v.sandbox_line || '';
    nosb.hidden = !v.sandbox_line;
    if (v.internet_why) { hsw.remove(); hnet.title = v.internet_why; } else { hnet.append(hsw); hnet.removeAttribute('title'); }
    drawHnet();
    running = !!v.job?.running;
    setUntil(running ? v.job?.command_left ?? null : null);
  }
  function onLive(p) {
    if (p.kind !== 'Shop') return;
    const e = p.e;
    // a job started here or from the panel saves the project first
    if (e.type === 'saved') { running = true; drawLive(); }
    if (e.type === 'ended') { running = false; setUntil(null); }
    if (e.type === 'cmd_start' && e.who === 'model') setUntil(e.limit ?? LIMIT);
    if (e.type === 'cmd_end' && e.who === 'model') setUntil(null);
  }
  hsw.addEventListener('click', async () => {
    const on = !netOn;
    tell('');
    try { await invoke('workshop_internet', { project: shown?.id, on }); } catch (e) { return tell(e); }
    netOn = on;
    drawHnet();
  });
  stopB.addEventListener('click', () => invoke('stop').catch(tell));
  extB.addEventListener('click', async () => {
    try { await invoke('workshop_extend'); } catch (e) { return tell(e); }
    if (until != null) { until += LIMIT * 1000; drawLive(); }
  });

  // back to the start view with the open project chosen, to pick another or give it a new job
  async function toStart(focus) {
    const v = shown;
    tell('');
    root.dataset.view = 'start';
    muted.textContent = 'Give the crew a folder and a job';
    await pick(Promise.resolve(v));
    left = v;
    back.replaceChildren(icl('chevr'), `Back to ${v.name}`);
    back.hidden = false;
    (focus === 'task' ? task : back).focus();
  }
  proj.addEventListener('click', () => (running ? tell(STOP_FIRST) : toStart()));
  newB.addEventListener('click', () => toStart('task'));
  back.addEventListener('click', () => { if (left) work(left); });

  task.addEventListener('input', drawStart);
  const [openBtn, newBtn] = root.querySelectorAll('.row2 button');
  openBtn.addEventListener('click', async () => {
    tell('');
    const path = await invoke('workshop_pick_folder').catch(e => { tell(e); return null; });
    if (path) pick(invoke('workshop_open', { path }));
  });
  newBtn.addEventListener('click', () => {
    let name = root.querySelector('.new-name');
    if (!name) {
      name = el('input', { type: 'text', className: 'new-name', placeholder: 'Name of the new project', spellcheck: false, autocomplete: 'off' });
      name.setAttribute('aria-label', 'Name of the new project');
      let making = false;
      name.addEventListener('keydown', async e => {
        if (e.key === 'Escape') return name.remove();
        if (e.key !== 'Enter' || making || !name.value.trim()) return;
        making = true;
        if (await pick(invoke('workshop_new', { name: name.value.trim() }))) name.remove();
        making = false;
      });
      newBtn.after(name);
    }
    name.focus();
  });
  drawMode();
  drawChosen();

  return {
    unsaved: () => code.unsaved(),
    async show(sub) {
      tell('');
      if (sub) {
        await refresh();
        const r = rows.find(x => x.id === sub);
        const v = r && await invoke('workshop_open', { path: r.path }).catch(e => { tell(e); return null; });
        if (v) return enter(v);
      }
      const v = await invoke('workshop_view').catch(() => null);
      if (v) return enter(v);
      muted.textContent = 'Give the crew a folder and a job';
      left = null;
      back.hidden = true;
      await refresh();
      root.dataset.view = 'start';
    },
  };
}
