// The Workshop's conversation column (s16 A–D): who works and for how long, the task, the
// model's words before its calls, the trail, the approval that waits, the summary with its
// four ways out, the Commit sheet and the Undo dialog, and the field to ask or steer.
// Model words, steps, commands, file names, drafted messages and errors are untrusted:
// they only ever become text nodes.
import { icl } from './icons.js';
import { nameOf } from './crew.js';
import { crewOf } from '../look/crew.js';
import { wing } from '../look/wing.js';
import { makeTrail } from '../trail.js';

const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); e.append(...kids); return e; };
const hhmm = secs => new Date(secs * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });
const clock = s => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
const plural = (n, w) => `${n} ${w}${n === 1 ? '' : 's'}`;
const counts = f => (f.binary ? 'binary' : [f.added && `+${f.added}`, f.removed && `−${f.removed}`].filter(Boolean).join(' ') || '0');
function took(ms) {
  const s = Math.round(ms / 1000), m = Math.floor(s / 60), h = Math.floor(m / 60);
  if (h) return `${h} h ${m % 60} min`;
  return m ? `${m} min ${s % 60} s` : `${s} s`;
}
const lines = l => (!l ? null : l[0] === l[1] ? `line ${l[0]}` : `lines ${l[0]} to ${l[1]}`);
const cap = s => s[0].toUpperCase() + s.slice(1);

// the mode chip, as the header's switch names them
const MODES = { everything: ['hand', 'Ask for everything'], risky: ['shield', 'Ask for risky'], free: ['box', 'Free in the sandbox'] };
// the approval's icon by the rule's group
const GROUP = { deletes: 'trash', history: 'branch', installs: 'package', network: 'globe', system: 'shield', secrets: 'file', unchecked: 'shield', everything: 'hand' };
const SAY = { idle: 'Ask or steer', asking: 'Or say what to do instead', done: 'Ask about it, or give it more', undone: 'Undone. Redo it from Sessions, or start a New job' };
const REDO = "The job's version is kept in Sessions, so this can be redone.";
const KEPT_AS_LEFT = p => `${p} kept as you left it: your edit and the job's touch the same lines.`;
// a press this soon after the approval appeared or got the keys was meant for something else
const ARM = 500;
// rows a list shows at most
const SHOW = 50, PLAN = 4000;

export function setupTalk({ col, invoke, Channel, see = () => {}, project = () => null }) {
  const face = el('span', { className: 'face' }), name = el('b', { className: 'echo' }), line = el('span');
  const time = el('time');
  const head = el('div', { className: 'cvh' }, face, el('div', { className: 'nm' }, name, line), time);
  const task = el('p', { className: 'task' });
  const ol = el('ol', { className: 'trail' }), pill = el('button', { type: 'button', className: 'done' });
  const plan = el('p', { className: 'plan' });
  const ask = el('div', { className: 'ask' });
  const sum = el('div', { className: 'sum' });
  const ends = el('div', { className: 'ends' });
  const left = el('div', { className: 'note2 left' });
  const said = el('p', { className: 'said' });
  said.setAttribute('aria-live', 'polite');
  // a screen reader hears a waiting yes without the keys leaving the field the person types in
  const heard = el('p', { className: 'hidden' });
  heard.setAttribute('aria-live', 'polite');
  const none = el('p', { className: 'none', textContent: 'No job in this project yet. New job gives the crew one.' });
  const body = el('div', { className: 'cvb' }, none, task, ol, pill, plan, ask, sum, ends, left, said, heard);
  const field = el('textarea', { rows: 1, spellcheck: true });
  field.setAttribute('aria-label', 'Ask or steer');
  const chip = el('span', { className: 'tchip' });
  const go = el('button', { type: 'button', className: 'round go' }, icl('send'));
  go.setAttribute('aria-label', 'Send');
  const foot = el('div', { className: 'cvf' }, el('div', { className: 'field3' }, field, el('div', { className: 'r3' }, chip, el('span', { className: 'grow' }), go)));
  const statL = el('span'), statR = el('span');
  const stat = el('div', { className: 'stat3' }, statL, el('span', { className: 'grow' }), statR);
  col.replaceChildren(head, body, foot, stat);

  const keep = button('check', 'Keep'), undoB = button('undo', 'Undo this job'), commitB = button('commit', 'Commit', 'b-primary'), goOn = button('again', 'Go on');
  ends.append(keep, undoB, commitB, goOn);

  // the job shown: its model, whether it runs, what it waits for, the turn, the clock, how it ended
  let model = '', running = false, wait = null, turn = null, endedAt = null, ended = null, summary = null;
  let words = '', fresh = true, trail = makeTrail(ol, pill), secs = 0, ticker = 0;
  // commands the person said yes to, for the summary
  const yeses = new Set();
  const crew = () => (model ? nameOf(model) : 'The crew');

  function button(icon, label, cls = 'b-quiet2') {
    return el('button', { type: 'button', className: `b-btn ${cls}` }, icl(icon), label);
  }
  const hide = (e, h) => { if (h && e.contains(document.activeElement)) field.focus(); e.hidden = h; };

  function drawHead() {
    const c = crewOf(model);
    let f = wing();
    if (c.small) { f = el('i', { className: 'crew' }); f.style.setProperty('--c', `url("${c.small}")`); }
    face.replaceChildren(f);
    name.textContent = crew();
    name.dataset.t = crew();
    const who = c.line ? c.line.split('.')[0] : crew();
    line.textContent = `${who}, ${running ? 'at work' : 'done'}`;
    time.textContent = clock(secs);
    time.classList.toggle('lv', running);
  }
  function drawStat() {
    field.placeholder = wait ? SAY.asking : running ? SAY.idle : ended?.state === 'undone' ? SAY.undone : SAY.done;
    field.setAttribute('aria-label', field.placeholder);
    if (running) {
      statL.textContent = turn ? `Turn ${turn.n} of ${turn.of}, ${Math.floor(turn.secs / 60)} min of ${Math.round(turn.of_secs / 60)}` : '';
      statR.textContent = wait ? 'The clock stops while it asks' : turn ? `Memory for this job ${turn.used}% used` : '';
      return;
    }
    statR.textContent = '';
    const at = endedAt != null ? `Ended ${hhmm(endedAt)}` : 'Ended';
    statL.textContent = !ended ? `${at}, nothing kept or undone yet` : ended.state === 'committed' ? `Committed ${ended.hash}` : ended.state === 'undone' ? 'Undone' : 'Kept';
  }
  function drawEnds() {
    const done = !running && summary;
    sum.hidden = ends.hidden = !done;
    if (!done) return;
    // what still works after how it ended: an undone job comes back only by Redo, in Sessions
    const st = ended?.state;
    // nothing changed: nothing to commit, and Undo only when the branch moved
    const none = !summary.files?.length && !summary.more_files;
    hide(keep, !!st);
    hide(commitB, none || st === 'committed' || st === 'undone');
    hide(undoB, (none && !summary.moved) || st === 'undone');
    hide(goOn, st === 'undone');
  }
  // the clock counts only while the job runs and nothing waits for the person
  function tick() {
    clearInterval(ticker);
    if (running && !wait) ticker = setInterval(() => { secs++; time.textContent = clock(secs); }, 1000);
  }
  function draw() { none.hidden = !!model; head.hidden = foot.hidden = stat.hidden = !model; drawHead(); drawStat(); drawEnds(); tick(); }

  // ---- the approval waiting (s16 B): only its own step's answer, never one given for it ----
  function drawAsk(p) {
    const answer = yes => {
      if (wait !== a || a.done) return;
      a.done = true;
      for (const b of ask.querySelectorAll('button')) b.disabled = true;
      invoke('approve', { id: p.id, yes }).catch(e => { said.textContent = String(e); });
    };
    // an always-ask card (a send, a new site) says its own yes and never takes Enter: a click, or Tab then Enter on it
    const always = p.group === 'always';
    const a = { id: p.id, shown: Date.now(), at: Date.now(), done: false, answer, always, run: p.tool === 'run' ? p.typed : null };
    const yes = always
      ? el('button', { type: 'button', className: 'b-btn b-primary' }, icl('check'), p.yes ?? 'Do it')
      : el('button', { type: 'button', className: 'b-btn b-primary' }, icl('check'), 'Do it', el('kbd', { textContent: 'Enter' }));
    const no = el('button', { type: 'button', className: 'b-btn b-quiet2' }, icl('x'), 'Not this', el('kbd', { textContent: 'Esc' }));
    yes.addEventListener('click', () => { if (Date.now() - a.shown >= ARM) answer(true); });
    no.addEventListener('click', () => answer(false));
    ask.replaceChildren(
      el('div', { className: 'top' }, el('span', { className: 'tile' }, icl(GROUP[p.group] ?? 'shield')), el('b', { textContent: p.what ?? '' }), el('time', { textContent: 'asks' })),
      ...(p.typed != null ? [el('div', { className: 'cmdl', textContent: p.typed })] : []),
      ...(p.note ? [el('p', { className: 'why', textContent: p.note })] : []),
      ...(p.rule ? [el('p', { className: 'rule', textContent: p.rule })] : []),
      el('div', { className: 'row' }, yes, no));
    // the keys stay where they are: Enter answers only once the person moved to the tile (click or Tab)
    ask.tabIndex = -1;
    ask.hidden = false;
    heard.textContent = `${crew()} asks: ${p.what ?? ''}. Do it or Not this is in the column.`;
    wait = a;
    trail.pause();
    drawStat();
    tick();
  }
  ask.addEventListener('focus', () => { if (wait) wait.at = Date.now(); });
  ask.addEventListener('keydown', e => {
    if (!wait) return;
    if (e.key === 'Escape') { e.preventDefault(); return wait.answer(false); }
    if (e.key !== 'Enter') { wait.at = Date.now(); return; }
    if (wait.always || e.target !== ask || e.repeat || Date.now() - wait.at < ARM) return;
    e.preventDefault();
    wait.answer(true);
  });
  function unask(id) {
    if (!wait || (id != null && wait.id !== id)) return;
    wait = null;
    heard.textContent = '';
    hide(ask, true);
    ask.replaceChildren();
    trail.resume();
    drawStat();
    tick();
  }

  // ---- the summary (s16 C) ----
  function drawSummary() {
    const files = summary.files ?? [];
    const rows = files.slice(0, SHOW).map(f => el('div', { className: 'cf' }, icl(/\.[a-z]+$/i.test(f.path) ? 'fcode' : 'file'),
      el('span', { className: 'p' }, el('span', { textContent: f.path }), ...(f.you ? [' ', el('span', { className: 'you2', textContent: 'you too' })] : [])),
      el('span', { className: 'dc', textContent: counts(f) })));
    const more = files.length - SHOW + (summary.more_files ?? 0);
    if (more > 0) rows.push(el('div', { className: 'ln2', textContent: `and ${more} more` }));
    const runs = new Map();
    for (const [c, exit] of summary.commands ?? []) runs.set(c, { n: (runs.get(c)?.n ?? 0) + 1, exit });
    const cmds = [...runs].slice(0, SHOW).map(([c, r]) => el('div', { className: 'ln2' },
      el('span', { textContent: r.n > 1 ? `${c}, ${r.n} runs` : c }),
      el('span', { textContent: r.exit == null ? 'stopped' : yeses.has(c) ? `you said yes${r.exit ? `, exit ${r.exit}` : ''}` : `${r.n > 1 ? 'last exit' : 'exit'} ${r.exit}` })));
    if (runs.size > SHOW) cmds.push(el('div', { className: 'ln2', textContent: `and ${runs.size - SHOW} more` }));
    sum.replaceChildren(
      el('h5', {}, 'Files changed', el('span', { textContent: files.length ? counts({ added: summary.added, removed: summary.removed }) : 'none' })),
      el('div', {}, ...rows),
      ...(cmds.length ? [el('h5', { textContent: 'Commands' }), el('div', {}, ...cmds)] : []),
      ...(summary.tests ? [el('h5', { textContent: 'Tests' }), el('div', { className: 'ln2' }, el('span', { textContent: summary.tests }))] : []));
  }
  function fold() {
    trail.end(null);
    const tile = el('span', { className: 'tile' }, icl('check'));
    pill.replaceChildren(tile, el('span', { textContent: `Worked ${took(summary.ms)}, ${plural(summary.steps, 'step')}` }), icl('chev'));
    pill.setAttribute('aria-expanded', 'false');
    pill.hidden = false;
    ol.hidden = true;
  }
  pill.addEventListener('click', () => {
    const open = ol.hidden;
    ol.hidden = !open;
    pill.setAttribute('aria-expanded', String(open));
  });

  // ---- the run's pieces ----
  function begin() {
    running = true;
    summary = null;
    ended = null;
    endedAt = null;
    turn = null;
    secs = 0;
    words = '';
    fresh = true;
    plan.textContent = '';
    left.replaceChildren();
    unask();
    trail = makeTrail(ol, pill);
    draw();
  }
  function end(s) {
    running = false;
    summary = s;
    endedAt = Math.floor(Date.now() / 1000);
    secs = Math.round(s.ms / 1000);
    unask();
    fold();
    drawSummary();
    draw();
  }
  function onShop(e) {
    // a run starts (here, Go on, or the panel's /code): who does it and the task come with the view
    if (e.type === 'saved') {
      begin();
      return invoke('workshop_view').then(v => {
        if (!v?.job || !running) return;
        model = v.job.model;
        task.textContent = v.job.task;
        task.hidden = false;
        draw();
      }).catch(() => {});
    }
    if (e.type === 'ended') return end(e.summary);
  }

  // the person's words: to the running job, or Go on with them once it ended
  async function send() {
    const text = field.value.trim();
    if (!text) return;
    said.textContent = '';
    try { await invoke('workshop_steer', { text }); } catch (e) { said.textContent = String(e); return; }
    if (field.value.trim() === text) field.value = '';
  }
  field.addEventListener('keydown', e => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); send(); } });
  go.addEventListener('click', send);

  keep.addEventListener('click', async () => {
    said.textContent = '';
    try { await invoke('workshop_keep', { project: project() }); } catch (e) { said.textContent = String(e); return; }
    ended = { state: 'kept' };
    drawStat();
    drawEnds();
  });
  goOn.addEventListener('click', async () => {
    said.textContent = '';
    const text = field.value.trim() || 'Go on.';
    try { await invoke('workshop_go_on', { text, on: new Channel() }); } catch (e) { said.textContent = String(e); return; }
    if (field.value.trim() === text) field.value = '';
  });
  commitB.addEventListener('click', openCommit);
  undoB.addEventListener('click', openUndo);

  // ---- the sheets over the workshop: Commit (s16 C) and Undo (s16 D) ----
  function sheet(cls, back) {
    const d = el('dialog', { className: `shop-sheet ${cls}` });
    d.addEventListener('close', () => { d.remove(); if (back?.isConnected && !back.hidden) back.focus(); else field.focus(); });
    document.body.append(d);
    return d;
  }

  let committing = false;
  async function openCommit() {
    if (committing) return;
    committing = true;
    said.textContent = `${crew()} drafts the message.`;
    let v;
    try { v = await invoke('workshop_commit_plan'); } catch (e) { said.textContent = String(e); return; } finally { committing = false; }
    said.textContent = '';
    const d = sheet('commit', commitB);
    const msg = el('textarea', { className: 'msg', rows: 6, spellcheck: true, value: v.message ?? '' });
    msg.setAttribute('aria-label', 'Commit message');
    const mine = new Map((v.mine ?? []).map(m => [m.path, m]));
    const shown = (v.files ?? []).slice(0, SHOW * 6);
    const boxes = shown.map(f => {
      const b = el('input', { type: 'checkbox', checked: !f.you });
      b.dataset.path = f.path;
      const m = mine.get(f.path);
      const yours = f.you ? [el('span', { className: 'ylab' }, icl('user'), 'You changed this too'),
        el('small', { textContent: `You edited ${m ? `${lines(m.lines) ?? 'it'} at ${hhmm(m.at)}` : 'it'}. Tick it to commit your edit along with the job's.` })] : [];
      return el('label', { className: f.you ? 'ck you' : 'ck' }, b, el('span', { className: 'nm2' }, el('span', { textContent: f.path }), ...yours), el('span', { className: 'dc', textContent: counts(f) }));
    });
    const more = (v.files?.length ?? 0) - shown.length + (v.more ?? 0);
    const ticked = el('span'), err = el('p', { className: 'said' });
    const cancel = el('button', { type: 'button', className: 'b-btn b-quiet' }, 'Cancel');
    const go = el('button', { type: 'button', className: 'b-btn b-primary' }, icl('commit'), el('span'));
    const why = el('span', { className: 'why' });
    cancel.addEventListener('click', () => d.close());
    const picked = () => boxes.map(l => l.querySelector('input')).filter(b => b.checked).map(b => b.dataset.path);
    function drawGo() {
      const n = picked().length;
      ticked.textContent = `${n} of ${boxes.length} ticked`;
      go.lastChild.textContent = `Commit ${plural(n, 'file')}`;
      // nothing to commit, or no words for it: the button goes and one line says why
      why.textContent = v.identity ?? (!n ? 'Tick a file to commit.' : !msg.value.trim() ? 'Write a message first.' : '');
      if (why.textContent && go.isConnected) { if (go === document.activeElement) cancel.focus(); go.remove(); }
      if (!why.textContent && !go.isConnected) cancel.after(go);
    }
    d.addEventListener('change', drawGo);
    msg.addEventListener('input', drawGo);
    let sending = false;
    go.addEventListener('click', async () => {
      if (sending) return;
      sending = true;
      err.textContent = '';
      let hash;
      try { hash = await invoke('workshop_commit', { project: project(), paths: picked(), message: msg.value }); } catch (e) { err.textContent = String(e); return; } finally { sending = false; }
      ended = { state: 'committed', hash: String(hash) };
      drawStat();
      drawEnds();
      d.close();
    });
    const where = v.branch ? `On ${v.branch}, ${v.after ? `after ${v.after}` : 'its first commit'}` : (v.after ? `After ${v.after}` : 'The first commit here');
    d.append(
      el('h3', {}, icl('commit'), v.branch ? `Commit to ${v.branch}` : 'Commit'),
      el('p', { className: 'sub', textContent: 'Exactly the files this job changed, whole files. Nothing is pushed anywhere.' }),
      el('div', { className: 'lab2' }, el('span', { textContent: `Message, drafted by ${crew()}. Change anything.` })),
      msg,
      el('div', { className: 'lab2' }, el('span', { textContent: 'Files' }), ticked),
      el('div', { className: 'cks' }, ...boxes, ...(more > 0 ? [el('p', { className: 'more', textContent: `and ${more} more, left out of this commit` })] : [])),
      err,
      el('div', { className: 'sfoot' }, icl('branch'), el('span', { textContent: where }), el('span', { className: 'grow' }), why, cancel));
    drawGo();
    d.showModal();
    msg.focus();
  }

  let undoing = false;
  async function openUndo() {
    if (undoing) return;
    undoing = true;
    said.textContent = '';
    let v;
    try { v = await invoke('workshop_undo_plan'); } catch (e) { said.textContent = String(e); return; } finally { undoing = false; }
    const d = sheet('undo', undoB);
    const mine = v.mine ?? [];
    const warn = el('p', { className: 'warn', textContent: 'Your shell in the terminal stops first, and whatever runs in it ends.', hidden: !v.shell });
    const err = el('p', { className: 'said' });
    const cancel = el('button', { type: 'button', className: 'b-btn b-quiet' }, 'Cancel');
    cancel.addEventListener('click', () => d.close());
    let sending = false;
    const act = (label, keepMine, cls) => {
      const b = el('button', { type: 'button', className: `b-btn ${cls}` }, label);
      b.addEventListener('click', async () => {
        if (sending) return;
        sending = true;
        err.textContent = '';
        let r;
        try { r = await invoke('workshop_undo', { project: project(), keepMine, shell: !!v.shell }); } catch (e) {
          err.textContent = String(e);
          // a shell may have started since the dialog opened: the plan says so again before another press
          const again = await invoke('workshop_undo_plan').catch(() => null);
          if (again) { v.shell = again.shell; warn.hidden = !v.shell; }
          return;
        } finally { sending = false; }
        ended = { state: 'undone' };
        const out = [...(r?.kept_as_left ?? []).map(KEPT_AS_LEFT), ...(r?.skipped ?? [])];
        left.replaceChildren(...out.slice(0, SHOW).map(t => el('div', {}, el('span', { textContent: t }))));
        drawStat();
        drawEnds();
        d.close();
      });
      return b;
    };
    const rows = mine.slice(0, SHOW).map(m => {
      const s = el('button', { type: 'button', className: 'b-btn b-quiet' }, icl('eye'), 'See');
      s.addEventListener('click', () => { d.close(); see(m.path); });
      const at = `${lines(m.lines) ? `${cap(lines(m.lines))}, at` : 'At'} ${hhmm(m.at)}.${m.job_too ? ' The job changed it too.' : ''}`;
      return el('div', { className: 'yrow' }, el('span', { className: 'tile' }, icl('user')), el('div', {}, el('b', { textContent: m.path }), el('span', { textContent: at })), s);
    });
    const n = mine.length + (v.mine_more ?? 0);
    if (n > rows.length) rows.push(el('p', { className: 'more', textContent: `and ${n - rows.length} more` }));
    const notes = [...(v.skipped ?? []).slice(0, SHOW).map(t => ['box', t]), ['history', REDO]];
    d.append(
      el('h3', {}, icl('undo'), 'Undo this job?'),
      el('p', { textContent: v.line ?? '' }),
      warn,
      ...(mine.length ? [el('p', { textContent: n === 1 ? 'You changed a file while the job ran:' : `You changed ${n} files while the job ran:` }), ...rows] : []),
      el('div', { className: 'note2' }, ...notes.map(([i, t]) => el('div', {}, icl(i), el('span', { textContent: t })))),
      err,
      el('div', { className: 'sfoot' }, cancel, el('span', { className: 'grow' }),
        ...(mine.length ? [act('Undo mine too', false, 'b-quiet2'), act('Keep mine', true, 'b-primary')] : [act('Undo this job', true, 'b-primary')])));
    d.showModal();
    cancel.focus();
  }

  draw();
  return {
    onPiece(p) {
      switch (p.kind) {
        case 'Words':
          if (fresh) { words = ''; fresh = false; }
          words = (words + (p.text ?? '')).slice(-PLAN);
          plan.textContent = words;
          return;
        case 'Retry':
          // the model is asked again: this turn's words go
          words = '';
          plan.textContent = '';
          return;
        case 'Step':
          fresh = true;
          return trail.step(p.tool, { key: p.id, text: p.text, doneText: p.done_text });
        case 'StepDone':
          // a run that waited and then ran: the person said yes (here or in the panel)
          if (wait?.id === p.id && wait.run != null) yeses.add(wait.run);
          unask(p.id);
          // the step's note says how it went: "Edited src/parse.rs, +5 −1"
          if (p.note) trail.step(trail.steps.find(s => s.key === p.id)?.kind ?? 'check', { key: p.id, doneText: p.note });
          return trail.close(p.id);
        case 'StepFailed':
          unask(p.id);
          return trail.fail(p.id, p.text);
        case 'Answered':
          // the yes came (here or in the panel): the step runs on, nothing waits for the person
          if (wait?.id === p.id && wait.run != null) yeses.add(wait.run);
          return unask(p.id);
        case 'Approve': return drawAsk(p);
        case 'Failed': return trail.fail('end', p.text);
        case 'Turn':
          turn = p;
          secs = p.secs;
          time.textContent = clock(secs);
          return drawStat();
        case 'Shop': return onShop(p.e);
      }
    },
    /* the job of the project shown, from its view: running, waiting, or ended */
    load(job) {
      model = job?.model ?? '';
      task.textContent = job?.task ?? '';
      task.hidden = !job;
      running = !!job?.running;
      summary = job?.summary ?? null;
      ended = job?.ended ?? null;
      endedAt = job?.ended_at ?? null;
      turn = job?.turn ? { n: job.turn[0], of: job.turn[1], secs: job.turn[2], of_secs: job.turn[3], used: job.turn[4] } : null;
      secs = summary && !running ? Math.round(summary.ms / 1000) : turn?.secs ?? 0;
      words = '';
      fresh = true;
      plan.textContent = '';
      left.replaceChildren();
      said.textContent = '';
      wait = null;
      heard.textContent = '';
      hide(ask, true);
      // the steps so far, as their sheet keeps them; an approval kept as a step shows the rule's shield
      trail = makeTrail(ol, pill);
      yeses.clear();
      for (const [i, s] of (job?.steps ?? []).entries()) {
        if (s.tool === 'ask' && s.text.startsWith('Asked to run ') && s.note?.includes('You said yes')) yeses.add(s.text.slice('Asked to run '.length));
        if (s.failed) trail.fail(`r${i}`, s.text);
        else { trail.step(s.tool === 'ask' ? 'shield' : s.tool, { key: `r${i}`, text: s.text, doneText: s.note ?? s.text }); trail.close(`r${i}`); }
      }
      if (summary && !running) { fold(); drawSummary(); }
      if (running && job.waiting) drawAsk(job.waiting);
      draw();
    },
    mode(k) { const [i, label] = MODES[k] ?? MODES.risky; chip.replaceChildren(icl(i), label); },
  };
}
