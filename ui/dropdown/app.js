// The dropdown: one field that holds every tool (add, Draw, dictate, talk out loud, send).
// The whole conversation stays on the sheet; each answer can be read aloud.
import { ic, tip } from './look/icons.js';
import { wing as makeWing, takeoff } from './look/wing.js';
import { stars } from './look/stars.js';
import { render } from './markdown.js';
import { setupModels, setupFirstRun } from './models.js';
import { setupPick, setupMachine } from './pick.js';
import { setupDrawing } from './drawing.js';
import { setupLive } from './live.js';
import { placeCard } from './place.js';
import { trace, clear } from './trace.js';
import { watchNow, short } from './now.js';
import { crewOf, setLooks } from './look/crew.js';
import { guess, aboutPicture } from './guess.js';
import { makeTrail, speaker, setupSpeaker, onTrailClick, useSwitch, APPROVALS } from './trail.js';
import { setupTools } from './tools.js';
import { runWork } from './work.js';
import { closeTray, setChip } from './trays.js';
import { setupDocuments, DOC } from './documents.js';
import { setupComputer } from './computer.js';
import { setupBrowse } from './browse.js';
import { setupCall, callCard } from './call.js';
import { useLight } from './look/light.js';

const { invoke, Channel } = window.__TAURI__.core;
const $ = s => document.querySelector(s);
const card = $('.card'), input = $('#q'), asked = $('.me'), answer = $('.answer');
const ctxEl = $('.turn .ctx'), togEl = $('.turn .tog');
const sheet = $('.sheet'), past = $('.past'), turn = $('.turn'), aloud = $('.turn .aloud'), copyBtn = $('.turn .copy'), trailEl = $('.turn .trail'), doneEl = $('.turn .done');
const logEl = $('.turn .log'), whoEl = $('.turn .who'), by = $('.turn .by'), laterEl = $('.turn .later'), sendBtn = $('#send'), pickBtn = $('#pick');
const drawBtn = $('#draw'), addBtn = $('#add'), docsBtn = $('#docs'), pcBtn = $('#pc'), chipEl = $('.chip'), readyEl = $('.foot .ready');
const stateEl = $('.foot .state'), detailEl = $('.foot .detail');
const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;

let status = { kind: 'Starting', text: '' };
let lastKind = null;
let pending = null;          // a question asked before the engine was ready
let messages = [];           // the conversation, as [role, text], with `true` third on a picture drawn
let later = [];              // questions asked while a picture is drawn, as [question, spoken]
let misses = 0;              // turns in a row not caught
// a picture in the conversation, as the models read it; the picture itself goes with a question about it
const DREW = 'I drew the picture you asked for. It is on the sheet.';
const LATER = "I'll answer when the picture is done";
// how sure the speech model must be of a turn heard right after the answer
// shortcut: one fixed line from Silero's averages (clean speech 0.9 and up); measure rooms if it bites
const UNSURE = 0.7;
let current = null;          // { stopped } for the answer being written
let selftest = null;         // set only by the end-to-end check (WILCO_SELFTEST=ask:<question>)
let pcPrivate = false;       // the backend said this is a check's own data folder (selftest_private)
const MAX_TURNS = 10;

/* the header: the wing, the model that answers, and the way to models and the full app;
   every icon button says its name, and its key, in a small label on hover and focus */
const wing = makeWing();
wing.id = 'wing';
$('.h').prepend(wing);
for (const [id, icon, label, key, where] of [
  ['models', 'boxes', 'Models', '', 'under'], ['full', 'max', 'Open the full app', '', 'under end'],
  ['back', 'chev', 'Back', 'Esc', 'under'], ['shelf-full', 'max', 'Open in the full app', '', 'under end'],
  ['add', 'plus', 'Add', '/'], ['draw', 'brush', 'Draw', 'Tab'], ['docs', 'doc', 'Documents', '/doc'], ['pc', 'monitor', 'Use this computer', '/pc'], ['mic', 'mic', 'Dictate', ''],
  ['voice', 'wave', 'Talk out loud', 'Ctrl Space', 'end'], ['send', 'send', 'Send', 'Enter', 'end'], ['stop', 'stop', 'Stop', '', 'end'],
  ['open', 'ext', 'Open the picture', ''], ['sheets', 'history', 'History', ''], ['fresh', 'newc', 'New conversation', 'Ctrl N', 'end'],
]) {
  const b = document.getElementById(id);
  b.append(ic(icon, id === 'back' ? 'left' : ''));
  tip(b, label, key, where);
}
$('#newest').prepend(ic('arrow', 'down'));
chipEl.querySelector('.x').append(ic('x'));
tip(chipEl.querySelector('.x'), 'Remove', '');
readyEl.querySelector('.disc').append(makeWing());
setupSpeaker(whoEl);
// the approval switch on the trail's cards: read fresh each time, so Settings' change shows
useSwitch({
  now: () => invoke('approvals'),
  flip: async () => {
    const next = (await invoke('approvals')) === 'all' ? 'risky' : 'all';
    await invoke('set_approvals', { approvals: next });
    return next;
  },
});
const hearEl = $('.who.hear'), heardEl = $('.heard'), hearTime = $('.who.hear time');
hearEl.prepend(makeWing());
aloud.prepend(ic('vol'));
copyBtn.prepend(ic('copy'));
$('#again').prepend(ic('again'));

/* the card is live while anything is being done: starting, answering, loading, downloading;
   the wing takes off as the work starts and flies gently until it is done */
const reasons = new Set();
function busy(reason, on) {
  const was = reasons.size > 0;
  if (on) reasons.add(reason); else reasons.delete(reason);
  if ((reasons.size > 0) === was) return;
  card.classList.toggle('live', !was);
  if (!was) takeoff(wing);
}

/* the footer: what the page is doing, unless the machine is doing something it does not
   know about (loading, unloading, downloading, starting the voice), which comes first */
let own = ['Getting ready', ''], line = null;
const PAGE_KNOWS = new Set(['Listening', 'Speaking', 'Drawing']);
function foot(state, detail = '') {
  own = [state, detail];
  paint();
}
function paint() {
  // work always comes first; a failure only when the page has nothing of its own to say
  const atRest = card.dataset.state === 'rest' && card.dataset.view !== 'first';
  const machine = line && !PAGE_KNOWS.has(line.state) && (line.level === 'work' || (line.level === 'fail' && atRest));
  let [s, d] = machine ? [line.state, line.detail] : own;
  if (!machine && line && s === 'Ready' && status.kind === 'Ready') d = line.detail;
  // the states check (WILCO_SELFTEST=states:<question>) hears every change of the footer
  if (selftest?.startsWith('states') && (stateEl.textContent !== s || detailEl.textContent !== d)) invoke('selftest_step', { step: `foot ${s} ${d}` });
  stateEl.textContent = s;
  detailEl.textContent = d;
  detailEl.title = d;
  // at rest with nothing to say, the line is who is ready (or who draws, writes out, looks)
  stateEl.parentElement.toggleAttribute('data-quiet', s === 'Ready' && !d);
  readyEl.hidden = !(s === 'Ready' && !d);
  // a failure: the wing drops a notch and the word goes red, until the engine is back
  // an answer or a picture that failed keeps the wing down until the next one starts
  const turnFailed = (current?.error && card.dataset.state === 'answered') || (card.dataset.state === 'drawn' && card.dataset.drawn === 'no');
  const failed = status.kind === 'Failed' || (machine && line.level === 'fail') || !!turnFailed;
  stateEl.classList.toggle('fail', failed);
  if (failed) card.dataset.fail = 'yes'; else delete card.dataset.fail;
  busy('machine', machine && line.level === 'work');
}

function show(s) {
  card.dataset.state = s;
  if (s === 'rest') today();
}

/* the start: today's sessions, newest first, three at most; looked at when the card comes to rest */
stars($('.stars'), 3);
const KIND_ICON = { ask: 'history', draw: 'img', listen: 'wave', speak: 'vol' };
const todayList = $('.today'), dayLabel = $('.start .day');
function today() {
  invoke('list_sheets').catch(() => []).then(all => {
    const start = new Date().setHours(0, 0, 0, 0) / 1000;
    const rows = (Array.isArray(all) ? all : []).filter(x => x.created >= start).sort((a, b) => b.created - a.created).slice(0, 3);
    dayLabel.hidden = !rows.length;
    todayList.replaceChildren(...rows.map(x => {
      const b = document.createElement('button'), t = document.createElement('span'), w = document.createElement('span');
      b.type = 'button';
      b.className = 'row';
      b.dataset.id = x.id;
      b.dataset.kind = x.kind;
      t.className = 'title';
      t.textContent = x.title || x.prompt;
      w.className = 'when';
      w.textContent = new Date(x.created * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });
      b.append(ic(KIND_ICON[x.kind] || 'file'), t, w);
      const li = document.createElement('li');
      li.append(b);
      return li;
    }));
  });
}
today();

/* the engine's state: looked at when it changes, never polled at rest */
let goingOn = false;         // the trail's Go on: the next job continues the stopped one
let retry = null;            // one look again after the answer, however often the engine changes meanwhile
async function poll(st = status) {
  status = st;
  if (card.dataset.state === 'asking') {
    retry ??= setTimeout(() => { retry = null; poll(status); }, 2000);
    return;
  }
  const was = lastKind;
  lastKind = status.kind;
  if (status.kind === 'Starting') {
    busy('start', true);
    foot('Getting ready', pending ? 'Your question goes in as soon as it is' : status.text);
    return;
  }
  if (status.kind === 'Failed') {
    busy('start', false);
    // no model to talk to: the first-run sheet says what to do instead
    if (!(await first.check())) foot('Could not start', status.text);
    else first.failed(status.text);
    return;
  }
  busy('start', false);
  first.done();
  if (was !== 'Ready') { shelf.refresh(); whoDoesIt(); pendingTalk(); }
  if (selftest === 'got' && was === 'Starting') {
    selftest = 'asked';
    const ids = (await invoke('models')).map(m => m.id).join(' ');
    invoke('selftest_step', { step: `models ${ids}` });
    setTimeout(() => invoke('selftest_step', { step: 'quit' }), 1000);
  }
  // WILCO_SELFTEST=record:<seconds>: record the microphone that long, write it down, report, quit
  if (selftest?.startsWith('record:')) {
    const secs = Number(selftest.slice(7));
    selftest = 'listening';
    writeDown('From the microphone', 'record', {}, true);
    const me = hearing;
    const wait = setInterval(() => {
      if (!me.recording) return;
      clearInterval(wait);
      invoke('selftest_step', { step: 'recording' });
      setTimeout(() => me.finish(true), secs * 1000);
    }, 100);
  }
  // WILCO_SELFTEST=listen:<file>: its path given in the box, as a person would paste it
  if (selftest?.startsWith('listen:')) {
    const file = selftest.slice(7);
    selftest = 'listening';
    window.wilcoAsk(file);
  }
  if (selftest?.startsWith('draw:')) {
    const prompt = selftest.slice(5);
    selftest = 'drawing';
    pickMode('draw');
    drawing.start(prompt);
  }
  if (selftest?.startsWith('get:')) {
    const repo = selftest.slice(4);
    selftest = `getting:${repo}`;
    shelf.get(repo);
  }
  if (selftest?.startsWith('load:')) {
    const id = selftest.slice(5);
    selftest = `loading:${id}`;
    shelf.show();
    setTimeout(() => invoke('load', { id }), 1500);
  }
  // WILCO_SELFTEST=speak:<words>: say them, report, quit
  if (selftest?.startsWith('speak:')) {
    const words = selftest.slice(6);
    selftest = 'speaking';
    readAloud(words, false, null);
  }
  // WILCO_SELFTEST=talk: talk hands-free, report each step, quit when nothing more is said; =call: as a call
  if (selftest === 'talk' || selftest === 'call') {
    const asCall = selftest === 'call';
    selftest = 'talking';
    if (asCall) startCall(); else talkPress();
  }
  if (selftest?.startsWith('states:')) {
    pending = selftest.slice(7);
    selftest = 'states';
  }
  if (selftest?.startsWith('ask:')) {
    pending = selftest.slice(4);
    selftest = 'asked';
  }
  // WILCO_SELFTEST=pc:<task>: start the private desk and do the task there (tools/check-computer.sh)
  if (selftest?.startsWith('pc:')) {
    const task = selftest.slice(3);
    selftest = 'pc';
    const step = t => invoke('selftest_step', { step: t });
    // it approves steps by itself only in a check's own data folder, never in a real one
    invoke('selftest_private').then(mine => {
      if (!mine) return step('Failed not a private check').then(() => step('quit'));
      pcPrivate = true;
      return invoke('start_desk').then(async () => {
        step('desk');
        // the test app goes on the desk as a person would open one: the tray's Open an app
        pc.open();
        await pc.refresh();
        const tray = document.querySelector('.tray .pc');
        tray.querySelector('button.apps').click();
        let app = null;
        for (let i = 0; i < 100 && !app; i++) {
          await new Promise(r => setTimeout(r, 50));
          app = [...tray.querySelectorAll('.applist .app')].find(b => b.textContent === 'Wilco desk test app');
        }
        if (!app) return step('Failed the test app is not among the apps').then(() => step('quit'));
        app.click();
        step('opened the test app');
        send(task, false, null, 'computer');
      });
    }).catch(e => step(`Failed ${e}`).then(() => step('quit')));
  }
  // WILCO_SELFTEST=screen:<task>: Your screen picked in the tray, as a person would, then the task
  // there (tools/check-screen.sh, where "your screen" is the check's own headless sway)
  if (selftest?.startsWith('screen:')) {
    const task = selftest.slice(7);
    selftest = 'screen';
    const step = t => invoke('selftest_step', { step: t });
    invoke('selftest_private').then(async mine => {
      if (!mine) return step('Failed not a private check').then(() => step('quit'));
      pcPrivate = true;
      pc.open();
      await pc.refresh();
      [...document.querySelectorAll('.tray .pc .mode button')].find(b => b.textContent === 'Your screen')?.click();
      for (let i = 0; i < 100 && !pc.yours; i++) await new Promise(r => setTimeout(r, 50));
      if (!pc.yours) return step('Failed Your screen was not picked').then(() => step('quit'));
      step('screen chosen');
      // a moment for the check's picture of the tray
      await new Promise(r => setTimeout(r, 1500));
      send(task, false, null, 'computer');
    }).catch(e => step(`Failed ${e}`).then(() => step('quit')));
  }
  // WILCO_SELFTEST=browse:<task>: Ask for risky in the Browse tray, then /browse the task (tools/check-browse-app.sh)
  if (selftest?.startsWith('browse:')) {
    const task = selftest.slice(7);
    selftest = 'browse';
    const step = t => invoke('selftest_step', { step: t });
    invoke('selftest_private').then(async mine => {
      if (!mine) return step('Failed not a private check').then(() => step('quit'));
      pcPrivate = true;
      // the switch as a person sets it: the tray's Ask for risky
      browse.open();
      await browse.refresh();
      [...document.querySelectorAll('.tray .browse .mode button')].find(b => b.textContent === 'Ask for risky')?.click();
      for (let i = 0; i < 100; i++) {
        const on = document.querySelector('.tray .browse .mode button[aria-pressed="true"]');
        if (on?.textContent === 'Ask for risky') { step('mode Ask for risky'); break; }
        await new Promise(r => setTimeout(r, 50));
      }
      send(task, false, null, 'browse');
    }).catch(e => step(`Failed ${e}`).then(() => step('quit')));
  }
  // WILCO_SELFTEST=code:<project>:<task>: open the project, Ask for risky, run /code there (tools/check-workshop.sh)
  if (selftest?.startsWith('code:')) {
    const rest = selftest.slice(5), cut = rest.lastIndexOf(':');
    const [path, task] = [rest.slice(0, cut), rest.slice(cut + 1)];
    selftest = 'code';
    const step = t => invoke('selftest_step', { step: t });
    invoke('selftest_private').then(async mine => {
      if (!mine) return step('Failed not a private check').then(() => step('quit'));
      pcPrivate = true;
      await invoke('workshop_open', { path });
      await invoke('set_approvals', { approvals: 'risky' });
      step('workshop open');
      send(task, false, null, 'code');
    }).catch(e => step(`Failed ${e}`).then(() => step('quit')));
  }
  if (waitingFile && status.kind === 'Ready') {
    hear(waitingFile);
  } else if (pending) {
    const q = pending;
    pending = null;
    send(q);
  } else if (card.dataset.state === 'rest' && card.dataset.view === 'ask') {
    foot('Ready');
  }
}

/* a check's card approved with Enter, as a person would: the keys moved to it first. An
   always-ask card never takes Enter: its own yes ("Send it") is clicked. A press the card's guard
   did not take (it had just moved) is pressed again, as a person would, up to four times */
function approveCard(me, p) {
  invoke('selftest_step', { step: `approve ${p.what}${p.typed != null ? `: ${p.typed}` : ''}${p.note ? ` (${p.note})` : ''}` });
  const press = n => {
    const box = me.trail.asking();
    if (!box || n > 4) return;
    if (n > 1) invoke('selftest_step', { step: `pressed again (${n}) ${p.group || ''}` });
    if (p.group === 'always') box.querySelector('.fix button')?.click();
    // the card that asks then: a repaint meanwhile draws it anew (and gives it the focus back)
    else me.trail.asking()?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    setTimeout(() => { if (me.trail.asking() === box) press(n + 1); }, 1000);
  };
  setTimeout(() => {
    if (p.group !== 'always') me.trail.asking()?.focus();
    setTimeout(() => press(1), 700);
  }, 100);
}

const both = (a, b) => p => { a(p); b(p); };

/* the computer check: every card is approved with Enter, as a person would; after the
   password field is refused, Stop (on Your screen the check presses Super+Esc instead); it
   reports each, and how the job ended */
function pcCheck(me, stopHere = true) {
  const step = t => invoke('selftest_step', { step: t });
  return p => {
    if (p.kind === 'Approve') approveCard(me, p);
    if (p.kind === 'StepFailed') {
      step(`failed ${p.text}`);
      if (p.text.includes('password') && stopHere) setTimeout(() => { step('stop'); $('#stop').click(); }, 1500);
    }
    if (p.kind === 'Done' || p.kind === 'Failed') {
      // no quit: the check kills Wilco outright, to see the desk go with it
      step(`ended ${p.kind} ${p.text || ''}`);
    }
  };
}

/* the Browse check: a card for other.test gets Not this; an always-ask card is first given Enter, which must
   not answer it, then clicked; every other card is approved with Enter. After the card field is
   refused, Stop. Each is reported, and how the job ended */
function browseCheck(me, then) {
  const step = t => invoke('selftest_step', { step: t });
  return p => {
    then(p);
    if (p.kind === 'Approve') {
      if (/other\.test/.test(`${p.what} ${p.note || ''}`)) return sayNo(me, p);
      if (p.group === 'always') return enterThenClick(me, p);
      approveCard(me, p);
    }
    if (p.kind === 'StepFailed') {
      step(`failed ${p.text}`);
      if (p.text.startsWith('Sign-in fields')) setTimeout(() => { step('stop'); $('#stop').click(); }, 1500);
    }
    if (p.kind === 'Done' || p.kind === 'Failed') step(`ended ${p.kind} ${p.text || ''}`);
  };
}
// Enter on an always-ask card, focused and waited on as a person would: it must still ask after it
function enterThenClick(me, p) {
  const step = t => invoke('selftest_step', { step: t });
  setTimeout(() => {
    const box = me.trail.asking();
    box?.focus();
    setTimeout(() => {
      box?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      setTimeout(() => {
        if (box?.isConnected && me.trail.asking() === box) step(`Enter left the always card asking: ${p.what}`);
        approveCard(me, p);
      }, 1000);
    }, 700);
  }, 100);
}
// a check's Not this, after the card has been in sight a while
function sayNo(me, p) {
  invoke('selftest_step', { step: `no ${p.what}${p.note ? ` (${p.note})` : ''}` });
  setTimeout(() => [...(me.trail.asking()?.querySelectorAll('.fix button') ?? [])].find(b => b.textContent.includes('Not this'))?.click(), 800);
}

/* the workshop check: every card approved; once the job ended, the check looks at the project and
   the full app; the panel shown again after that (wilco toggle), the job is undone */
function codeCheck(me) {
  const step = t => invoke('selftest_step', { step: t });
  return p => {
    if (p.kind === 'Approve') approveCard(me, p);
    if (p.kind === 'StepFailed') step(`failed ${p.text}`);
    if (p.kind === 'Done' || p.kind === 'Failed') {
      selftest = 'code-ended';
      step(`workshop ended ${p.kind} ${p.text || ''}`);
    }
  };
}
async function codeUndo() {
  const step = t => invoke('selftest_step', { step: t });
  try {
    const plan = await invoke('workshop_undo_plan');
    const v = await invoke('workshop_view');
    const r = await invoke('workshop_undo', { project: v?.id, shell: plan.shell });
    step(`undo ${r.files} files${r.skipped.length ? `, left: ${r.skipped.join(' ')}` : ''}`);
  } catch (e) { step(`Failed undo ${e}`); }
}

/* the states check: after the answer, Running now; then Unload the model from there, see it go, quit */
async function statesCheck(model) {
  const step = t => invoke('selftest_step', { step: t });
  const until = async (ok, ms = 60000) => { for (let t = 0; t < ms && !ok(); t += 250) await new Promise(r => setTimeout(r, 250)); return ok(); };
  selftest = 'states-after';
  step('done');
  await new Promise(r => setTimeout(r, 2000));
  shelf.show();
  const row = () => document.querySelector(`.running .run[data-kind="model"][data-id="${CSS.escape(model)}"]`);
  await until(() => row()?.dataset.state === 'Ready');
  step(`shelf ${row()?.querySelector('.meta')?.textContent}`);
  await new Promise(r => setTimeout(r, 3000));
  row()?.querySelector('button.act')?.click();
  step('unload');
  step((await until(() => !row())) ? 'unloaded' : 'still there');
  await new Promise(r => setTimeout(r, 3000));
  step('quit');
}

/* the app's live picture: the engine, the footer's line, Running now */
function onNow(n) {
  if (n.line) { line = n.line; loadStep(); }
  if (n.running) { running = n.running; shelf.now(n); pickPop.now(n); machine.now(n); }
  const was = JSON.stringify(status);
  if (n.engine && JSON.stringify(n.engine) !== was) poll(n.engine);
  else paint();
}

/* the conversation: a finished turn moves up the sheet, newest at the bottom */
function archive() {
  if (!['answered', 'drawn'].includes(card.dataset.state) || !(asked.textContent || answer.textContent)) return drawing.clear();
  const old = turn.cloneNode(true);
  old.className = turn.classList.contains('said') ? 'turn was said' : 'turn was';
  old.querySelector('#again').remove();
  old.querySelector('.tog').remove();
  old.querySelectorAll('.fix').forEach(f => f.remove());
  old.querySelector('.me').className = 'q';
  old.querySelector('.answer').className = 'a';
  old.querySelector('#hatch')?.remove();
  old.querySelector('.later')?.remove();
  const fig = old.querySelector('figure'), img = fig.querySelector('img');
  if (fig.hidden || !img || img.hidden) fig.remove(); else { fig.className = 'picture'; fig.dataset.path = drawing.path || ''; }
  // an answer still being read takes its Stop reading up with it; the new answer starts unread
  if (reading?.btn === aloud) { reading.btn = old.querySelector('.aloud'); setAloud(aloud, false); }
  else setAloud(old.querySelector('.aloud'), false);
  past.append(old);
  lighten();
  asked.textContent = '';
  answer.textContent = '';
  by.textContent = '';
  resetActs();
  drawing.clear();
  stick = true;
  placed = sheet.scrollTop;
}

function resetActs() {
  delete turn.dataset.call;
  ctxEl.hidden = togEl.hidden = true;
  ctxEl.replaceChildren();
  aloud.hidden = copyBtn.hidden = true;
  turn.querySelector('.acts .cites')?.remove();
  turn.classList.remove('said');
  logEl.textContent = '';
  whoEl.hidden = true;
  makeTrail(trailEl, doneEl);
}

/* a step that failed for room on the graphics card: the biggest other model on the card can make room */
// the backend's own sentences: an answer's model that could not load, a picture that could not be drawn
const ROOM = /^No room on the graphics card for |too full/;
let running = [];            // what is in memory now, from the app's live picture
function roomFix(error, needed) {
  if (!error || !ROOM.test(error)) return null;
  const other = running.filter(t => t.kind === 'model' && t.gpu > 0 && t.id !== needed).sort((a, b) => b.gpu - a.gpu)[0];
  if (!other) return null;
  const act = b => {
    b.disabled = true;
    invoke('unload', { id: other.id }).then(() => $('#again').click(), err => { b.disabled = false; foot('Not done', String(err)); });
  };
  return { label: `Unload ${nameOf(other.id)} and go on`, icon: 'power', act };
}
// a model as people know it: its crew name, else its short id
const nameOf = id => crewOf(id).name || short(id);
/* the machine's line while the answer waits: a model loading shows as a step with its percent */
function loadStep() {
  const me = current;
  if (!me || me.done || card.dataset.state !== 'asking' || !turn.classList.contains('said')) return;
  const m = line && ['Loading', 'Waking'].includes(line.state) && /^(.*?) · (\d+)%/.exec(line.detail);
  if (m) return me.trail.step('load', { name: crewOf(m[1]).name || m[1], pct: Number(m[2]) });
  me.trail.close('load');
}

/* a question asked while a picture is drawn: never dropped, answered when the picture is done */
function wait(q, spoken) {
  later.push([q, spoken]);
  showLater();
  foot('Drawing', LATER);
  if (selftest === 'talking') invoke('selftest_step', { step: `waiting ${q}` });
}
function showLater() {
  laterEl.textContent = later.map(l => l[0]).join('\n');
  laterEl.hidden = !later.length;
}
function nextLater() {
  if (!later.length || drawing.active || (current && !current.done)) return false;
  const [q, spoken] = later.shift();
  showLater();
  send(q, spoken);
  return true;
}

// only the last 3 pictures stay on the sheet as images (the page may show only PNG data, not
// files); older ones become a line that opens the saved file
const KEEP_PICTURES = 3;
function lighten() {
  const pics = past.querySelectorAll('figure.picture');
  for (const fig of [...pics].slice(0, -KEEP_PICTURES)) {
    const line = document.createElement('p'), open = document.createElement('button');
    line.className = 'picture-line';
    line.textContent = `Picture: ${fig.querySelector('img').alt} — `;
    open.className = 'plain'; open.type = 'button'; open.textContent = 'Open';
    const path = fig.dataset.path;
    open.addEventListener('click', () => invoke('open_picture', { path }).catch(e => foot('Not opened', String(e))));
    line.append(open);
    fig.replaceWith(line);
  }
}

let lastWords = false;       // the newest ask was answered in words (a failed one left nothing in `messages`)
let lastAsk = null;          // [question, spoken] of the newest ask, for Again
let stick = true;            // follow the newest words, unless the person scrolled up to read
let anchor = 'end';          // an answer is followed as it is written; a picture or a recording's words from their start
let placed = 0;              // where the sheet was last seen at rest: by follow or by its scroll event
const behind = () => card.toggleAttribute('data-behind', !stick && sheet.scrollHeight > sheet.clientHeight + 24);
const near = () => sheet.scrollHeight - sheet.scrollTop - sheet.clientHeight < 24;
function follow() {
  // the person scrolled up and new words landed before its scroll event: they read where they went
  if (stick && sheet.scrollTop < placed - 1) stick = near();
  if (stick) sheet.scrollTop = anchor === 'start' ? turn.offsetTop - 24 : sheet.scrollHeight;
  placed = sheet.scrollTop;
  behind();
}
sheet.addEventListener('scroll', () => {
  stick = near();
  placed = sheet.scrollTop;
  behind();
});
// a step's ticking clock is not new words: it never moves the sheet
new MutationObserver(ms => { if (ms.some(m => m.target.nodeName !== 'TIME')) follow(); }).observe(sheet, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ['src', 'hidden'] });
// a card that asks is always seen: the sheet goes to it, however far up the person was reading
function toNewest() { stick = true; placed = sheet.scrollTop; follow(); }
$('#newest').addEventListener('click', toNewest);

/* asking: a spoken question is answered aloud too, a typed one only in words */
// `image`: a picture the person added (a path, or a pasted screenshot as a data: address);
// `kind`: a job with tools (documents, computer, browse) instead of a plain answer
function send(q, spoken = false, image = null, kind = null) {
  archive();
  anchor = 'end';
  // a question about the conversation's picture goes with it to the model that reads pictures
  // a spoken one is the call's: the talk model answers it
  const picture = !!image || (!spoken && messages.some(m => m[2]) && aboutPicture(q));
  // whole turns only, oldest first, so it always starts with a question
  messages = [...messages, ['user', q]].slice(-(MAX_TURNS * 2 - 1));
  asked.textContent = q;
  answer.textContent = '';
  turn.classList.add('said');
  lastAsk = [q, spoken, image, kind];
  const going = goingOn;
  goingOn = false;
  show('asking');
  shelf.hide();
  busy('answer', true);
  foot('Thinking');
  clearTrace();
  const me = { stopped: false, words: '', model: '', spoken, picture, kind, t0: Date.now(), trail: makeTrail(trailEl, doneEl) };
  current = me;
  speaker(whoEl, picture ? roleIds.see : kind ? roleIds.work : roleIds.talk);
  me.trail.step('read');
  // a call shows no words until hang up: no note to read there
  if (!call.open) pickPop.language(q, picture ? 'see' : spoken ? 'talk-spoken' : 'talk', asked);
  liveNow();
  const words = text => {
    me.trail.step('write');
    foot('Writing', me.model);
    me.words += text;
    answer.replaceChildren(render(me.words));
    if (me.line) { me.line.write(me.words); liveNow(); }
  };
  if (kind) {
    const live = f => (...a) => { if (me === current && !me.stopped && !me.done) f(...a); };
    if (kind === 'computer') pc.running(true);
    if (kind === 'browse' && !browse.isOpen) browse.open();
    if (kind === 'code') codeTurn(me);
    lastEsc = 0;
    runWork(kind, {
      invoke, Channel, trail: me.trail, messages: messages.map(([r, t]) => [r, t]),
      onWords: live(words),
      onUnsay: live(n => { me.words = me.words.slice(0, me.words.length - n); answer.replaceChildren(render(me.words)); }),
      onEnd: live(e => finish(me, e)), goingOn: going,
      goOn: () => { goingOn = true; $('#again').click(); goingOn = false; },
      onWait: live(on => { if (on) toNewest(); if (!!me.waiting !== on) { me.waiting = on; jobFoot(me); } }), onNote: live(text => foot('Not done', text)),
      // a PDF the job saved goes to Documents with one tap, after the job too
      onRead: path => docs.add([path]),
      // a desk job's pieces go to its tray; in the computer check, to the check instead
      onPiece: kind === 'code' && selftest === 'code' && pcPrivate ? codeCheck(me)
        : kind === 'browse' && selftest === 'browse' && pcPrivate ? browseCheck(me, live(browse.onPiece))
        : kind === 'browse' ? live(browse.onPiece)
        : kind !== 'computer' ? null : selftest === 'pc' && pcPrivate ? pcCheck(me)
        : selftest === 'screen' && pcPrivate ? both(pcCheck(me, false), live(pc.piece)) : live(pc.piece),
      // the job clock as the workshop counts it (it stops while a yes waits)
      onShop: live(p => { if (p.kind === 'Turn') { me.secs = p.secs; if (own[1] === me.shown) jobFoot(me); } }),
      crew: () => { const who = me.model || roleIds.work; return who ? nameOf(who) : 'Wilco'; },
    }).then(live(m => { me.model = m || ''; if (m) speaker(whoEl, m); if (m && kind === 'code') shopLine(me); if (!me.words) jobFoot(me); }));
    return;
  }
  const on = new Channel();
  on.onmessage = piece => {
    if (me !== current || me.stopped) return;
    if (piece.kind === 'Thinking') { me.trail.think(piece.text); return foot('Thinking'); }
    if (piece.kind === 'Words') return words(piece.text);
    finish(me, piece.kind === 'Failed' ? piece.text : null);
  };
  if (spoken) voiceTurn = me;
  // in a call the answer is a line of the tape, and the turn is the call's (one card once hung up)
  if (spoken && call.open) { me.line = call.them(); turn.dataset.call = callNo; liveNow(); }
  const said = new Channel();
  said.onmessage = v => {
    if (me !== voiceTurn) return;
    if (v.kind === 'Level') {
      me.levels = (me.levels || 0) + 1;
      me.loudest = Math.max(me.loudest || 0, v.level);
      // the first sound: from now on it is speaking (until then the call is thinking)
      if (!me.playing) {
        me.playing = true;
        me.line?.playing();
        setTalk('speaking');
        if (me.done) speakingFoot(me.model);
      }
      return live.level(v.level);
    }
    if (v.kind === 'Waiting') return foot('Speaking', v.text);
    // the first sentence turns the pen into words: the band goes flat until the sound starts
    if (v.kind === 'Sentence') { me.line?.sentence(v.text); return liveNow(); }
    if (v.kind === 'Spoken') return me.line?.spoken(v.words);
    if (v.kind === 'Speaking') {
      me.speaking = true;
      me.line?.voice(!!v.own);
      busy('speak', true);
      if (selftest === 'talking') invoke('selftest_step', { step: 'speaking' });
      // a spoken conversation listens while the answer is said, so the person can cut in
      if (handsFree) listenAgain(true);
      return;
    }
    voiceTurn = null;
    me.line?.end();
    busy('speak', false);
    // the turn listening under the voice comes into view, unless the voice failed
    const next = hearing?.overVoice ? hearing : null;
    if (!next) setTalk(null);
    if (v.kind === 'Failed' && v.text !== 'Stopped.') foot('Not said', v.text);
    else if (me.done && !me.stopped && !me.error) foot('Done', me.model);
    if (!next && nextLater()) return;
    // the talk check goes on until nothing more is said: the hands-free end quits it
    // with how often the strands were told the voice's loudness while it spoke
    if (selftest === 'talking') invoke('selftest_step', { step: `said ${v.kind} ${v.text || ''} strands ${me.levels || 0} loudest ${(me.loudest || 0).toFixed(2)}` });
    // a failed answer keeps its reason on the card, and the microphone stays off
    if (next && !me.error && (v.kind === 'Done' || v.text === 'Stopped.')) next.live();
    else if (next) next.finish(false);
    else if (v.kind === 'Done' && !me.error) listenAgain();
  };
  invoke('ask', { messages: messages.map(([r, t]) => [r, t]), on, speak: spoken, picture, ...(image && { image }), voice: said }).then(m => { me.model = m || ''; if (m && me === current) { speaker(whoEl, m); if (call.open) call.who(m); } }, e => {
    if (voiceTurn === me) voiceTurn = null;
    finish(me, String(e));
  });
}

function finish(me, error) {
  if (me.done) return;
  me.done = true;
  me.error = error;
  // a job the computer checks started that could not start says why
  if (error && pcPrivate && (selftest === 'pc' || selftest === 'screen')) invoke('selftest_step', { step: `ended Error ${error}` });
  const end = Date.now();
  // the step that was running is the one that failed, in the backend's own words, with its fix if there is one
  const failed = me.stopped ? null : error;
  if (me.stopped && me.kind) me.trail.stop();
  if (me.kind === 'computer') pc.running(false);
  // the job ended (or was stopped): what the browser holds now
  if (me.kind === 'browse') browse.refresh();
  if (me.kind === 'code') { clearInterval(me.tick); input.placeholder = PLACEHOLDER[mode]; }
  me.trail.end(failed, roomFix(failed, me.model || (me.picture ? roleIds.see : roleIds.talk)) ?? shopFix(failed));
  lastWords = !!me.words;
  // a question with no answer is dropped, so the conversation keeps alternating; an answer
  // cut into out loud keeps only what was said
  if (me.words) messages.push(me.msg = ['assistant', me.said != null ? told(me.said) : me.words]);
  else { messages.pop(); me.line?.drop(); }
  show('answered');
  busy('answer', false);
  liveNow();
  if (me.words) {
    aloud.dataset.words = me.words;
    aloud.hidden = !!canHere.voice;
    copyBtn.hidden = false;
    if (me.kind === 'documents') docs.cite(turn.querySelector('.acts'), me.words);
  }
  if (me.model && me.words) logEl.textContent = `${nameOf(me.model)}, ${end - me.t0 < 500 ? '<1' : Math.round((end - me.t0) / 1000)} s, over`;
  if (selftest === 'talking') invoke('selftest_step', { step: `answered by ${me.model || '?'}${me.picture ? ' with the picture' : ''}: ${me.words.replace(/\s+/g, ' ')}` });
  if (error) {
    // the reason stays on the card, in the failed step, not only in the footer
    foot('Stopped', error);
    if (selftest === 'talking') invoke('selftest_step', { step: `Failed ${error}` }).then(() => invoke('selftest_step', { step: 'quit' }));
  } else {
    if (!me.stopped && me === voiceTurn && me.speaking) speakingFoot(me.model || '');
    else foot(me.stopped ? 'Stopped' : 'Done', me.model || '');
    const seed = (me.words.length * 7919 + Date.now()) % 100000;
    localStorage.setItem('wilco.trace', String(seed));
    drawTrace(seed, true);
  }
  if (!(me === voiceTurn && me.speaking)) nextLater();
  callNow();
  if (selftest === 'states') statesCheck(me.model);
  if (selftest === 'asked') {
    invoke('selftest_step', { step: 'done' });
    setTimeout(() => invoke('selftest_step', { step: 'quit' }), 4000);
  }
}

/* Ask or Draw: what Enter, or a spoken question, does with the words; the Draw button, pressed with
   the box empty, changes it until changed back */
let mode = 'ask';
let slashing = false;        // the "/" menu is open on a word typed in the field
let adding = null;           // 'recording' or 'photo', chosen from the menu: its path or picture is wanted, until words are typed
let added = null;            // what was added, shown as a chip in the field: { kind, name, path } or a pasted { kind: 'photo', name, data }
const PLACEHOLDER = { ask: 'Ask anything', draw: 'Describe a picture', recording: "Paste a recording's path, or drop it here", photo: "Paste a screenshot or a picture's path, or drop it here" };
function pickMode(m) {
  if (m === 'draw' && canHere.draw) return foot('Not here', canHere.draw);
  adding = null;
  mode = m;
  card.dataset.mode = m;
  input.placeholder = PLACEHOLDER[m];
  flip = null;
  showField();
}
function startAdding(kind) {
  flip = null;
  adding = kind;
  input.placeholder = PLACEHOLDER[kind];
  showField();
}
function setAdded(a) {
  added = a;
  adding = null;
  input.placeholder = PLACEHOLDER[mode];
  chipEl.hidden = !a;
  if (a) {
    chipEl.querySelector('.what').replaceChildren(ic(a.kind === 'photo' ? 'img' : 'ear'), a.name);
    chipEl.title = a.path || a.name;
  }
  showField();
}
chipEl.querySelector('.x').addEventListener('click', () => { setAdded(null); input.focus(); });
/* what was added goes: a recording is written out, a picture goes with the question */
function sendAdded(q) {
  const a = added;
  if (a.kind === 'recording') {
    if (drawing.active) return foot('Drawing', 'Give the recording once the picture is done');
    setAdded(null);
    return hear(a.path);
  }
  if (drawing.active) return foot('Drawing', 'Ask about the picture once this one is done');
  if (status.kind !== 'Ready') return foot('Getting ready', 'Ask about the picture once it is');
  input.value = '';
  flip = null;
  setAdded(null);
  waitingFile = null;
  send(q || 'What is in this picture?', false, a.path || a.data);
}
/* with documents attached, Enter asks about them */
function sendDocs(q) {
  if (!q) return;
  if (docs.reading) return foot('Reading', 'Ask once the documents are read');
  if (drawing.active) return foot('Drawing', 'Ask about the documents once the picture is done');
  if (status.kind !== 'Ready') return foot('Getting ready', 'Ask about the documents once it is');
  input.value = '';
  flip = null;
  waitingFile = null;
  closeTray();
  showField();
  send(q, false, null, 'documents');
}
/* with the private desk's tray open, Enter gives the task to the one who looks; the tray stays */
function sendComputer(q) {
  if (drawing.active) return foot('Drawing', 'Give the task once the picture is done');
  if (status.kind !== 'Ready') return foot('Getting ready', 'Give the task once it is');
  input.value = '';
  flip = null;
  waitingFile = null;
  showField();
  send(q, false, null, 'computer');
}
/* /browse <task>, or the task with the Browse tray open: the crew's browser on the private desk; the tray stays */
async function sendBrowse(task) {
  if (added || docs.count) return foot('Not done', "Attachments don't go to Browse.");
  if (!toolsHere.browse) await readTools();
  const t = toolsHere.browse;
  if (!t) return foot('Not done', toolsFailed ? 'Could not check the tools. Try again.' : 'Browse is not offered here.');
  if (!t.works) return foot('Not done', t.why || '');
  if (!task.trim()) return foot('Not done', 'Write the task after /browse');
  if (drawing.active) return foot('Drawing', 'Give the task once the picture is done');
  if (status.kind !== 'Ready') return foot('Getting ready', 'Give the task once it is');
  input.value = '';
  flip = null;
  waitingFile = null;
  showField();
  send(task.trim(), false, null, 'browse');
}
/* /code <task>: a workshop job on the project used last, followed here like any tool job (s16 F) */
const NO_PROJECT = 'Open a project in the workshop first.';
const shopFix = e => (e === NO_PROJECT ? { label: 'Open the workshop', icon: 'max', act: () => openApp('workshop') } : null);
const took = s => (s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60} s`);
function sendCode(task, q) {
  const t = toolsHere.code;
  if (!t.works) return foot('Not done', t.why || '');
  if (!task.trim()) return foot('Not done', 'Write the task after /code');
  if (drawing.active) return foot('Drawing', 'Give the task once the picture is done');
  if (status.kind !== 'Ready') return foot('Getting ready', 'Give the task once it is');
  input.value = '';
  flip = null;
  waitingFile = null;
  showField();
  send(task.trim(), false, null, 'code');
  asked.textContent = q;
}
function codeTurn(me) {
  input.placeholder = 'Steer the job';
  me.secs = 0;
  // the foot counts on, unless something else was said there since
  me.tick = setInterval(() => { if (!me.waiting) me.secs++; if (own[1] === me.shown) jobFoot(me); }, 1000);
}
// the job started: where it works and how it asks, from the workshop's own view; the way there
function shopLine(me) {
  togEl.hidden = false;
  invoke('workshop_view').then(v => {
    if (!v || me !== current) return;
    me.place = v.name;
    ctxEl.replaceChildren(ic('term'), `Workshop, ${v.name}, ${APPROVALS[v.mode] ?? ''}`);
    ctxEl.hidden = false;
    if (own[1] === me.shown) jobFoot(me);
  }).catch(() => {});
}
async function steer(text) {
  try { await invoke('workshop_steer', { text }); } catch (e) { return foot('Not done', String(e)); }
  if (input.value.trim() === text) input.value = '';
  showField();
}
const drawing = setupDrawing({
  invoke, Channel, busy, show,
  // a question waiting for the picture stays in the footer over the steps; listening shows its own
  foot: (s, d) => {
    if (hearing?.talk && !hearing.overVoice && s === 'Drawing') return;
    foot(s, later.length && s === 'Drawing' ? LATER : d);
  },
  extra: () => ({ fresh: messages.length === 0 }),
  drawer: () => drawsId,
  fixFor: error => roomFix(error, drawsId),
  // the picture is part of the conversation; then what was asked while it was drawn
  after: (job, p) => {
    if (p.kind === 'Done') messages = [...messages, ['user', job.asked], ['assistant', DREW, true]].slice(-(MAX_TURNS * 2));
    if (selftest === 'talking') invoke('selftest_step', { step: p.kind === 'Done' ? `drew ${p.path}` : `Not drawn ${p.text}` });
    nextLater();
  },
  // a new picture, or Again, leaves the last one in the conversation above it
  before: () => { archive(); anchor = 'start'; pending = waitingFile = null; shelf.hide(); clearTrace(); },
  // the end-to-end check (WILCO_SELFTEST=draw:<description>): report each piece, quit when done
  onPiece: p => {
    if (selftest !== 'drawing') return;
    invoke('selftest_step', { step: p.kind === 'Step' ? `step ${p.done} ${p.total} ${p.preview ? 'preview' : ''}` : `${p.kind} ${p.path || p.text || ''}` });
    if (p.kind === 'Done' || p.kind === 'Failed') setTimeout(() => invoke('selftest_step', { step: 'quit' }), 3000);
  },
});

// a recording or a video, by where it is: written down, whatever is chosen; a picture, for the model that reads pictures
const RECORDING = /\.(mp3|wav|ogg|oga|opus|flac|m4a|aac|wma|webm|mp4|mkv|mov|avi|m4v)$/i;
const PICTURE = /\.(png|jpe?g|gif|bmp)$/i;   // what the engine can read (not webp)
const isPath = (s, kind) => {
  const p = s.replace(/^['"]|['"]$/g, '');
  return /^(\/|~\/|file:\/\/)/.test(p) && kind.test(p);
};
const isRecording = s => isPath(s, RECORDING);

$('.ask').addEventListener('submit', e => {
  e.preventDefault();
  if (hearing?.talk) return hearing.finish(true);
  const q = input.value.trim();
  // while a workshop job runs, the words steer it
  if (card.dataset.state === 'asking') return q && current?.kind === 'code' && !current.done ? steer(q) : undefined;
  if (!q && !added) return;
  heardEl.textContent = '';
  const code = /^\/code(?:\s+([\s\S]*))?$/.exec(q);
  if (code) {
    // the words stay in the field, and what the tray holds stays there too
    if (added || docs.count) return foot('Not done', "Attachments don't go to the workshop.");
    if (!toolsHere.code) return codeLater(code[1] ?? '', q);
    return sendCode(code[1] ?? '', q);
  }
  const browsing = /^\/browse(?:\s+([\s\S]*))?$/.exec(q);
  if (browsing) return sendBrowse(browsing[1] ?? '');
  if (added) return sendAdded(q);
  if (pc.isOpen) return sendComputer(q);
  if (browse.isOpen) return sendBrowse(q);
  if (docs.count) return sendDocs(q);
  if (drawing.active && isRecording(q)) return foot('Drawing', 'Give the recording once the picture is done');
  const g = flip ? { mode: flip.to, text: q } : guess(q, mode);
  if (g.mode === 'draw' && canHere.draw) return foot('Not here', canHere.draw);
  if (g.mode === 'speak' && canHere.voice) return foot('Not here', canHere.voice);
  if (g.mode === 'draw' && drawing.active) return foot('Drawing', 'One picture at a time. Ask again once this one is done');
  input.value = '';
  flip = null;
  adding = null;
  input.placeholder = PLACEHOLDER[mode];
  showField();
  if (isRecording(q)) return hear(q);
  if (g.mode === 'draw') return drawing.start(g.text, q, g.text !== q ? `Drawing: ${g.text}` : '');
  if (g.mode === 'speak') return readThis(g.text);
  if (drawing.active) return wait(q, false);
  waitingFile = null;
  if (status.kind !== 'Ready') {
    archive();
    pending = q;
    asked.textContent = q;
    answer.textContent = '';
    show('waiting');
    foot('Getting ready', 'Your question goes in as soon as it is');
    return;
  }
  send(q);
});
// typing takes over from the voice: the hands-free conversation ends
input.addEventListener('input', () => {
  handsFree = false;
  if (adding && input.value.trim()) { adding = null; input.placeholder = PLACEHOLDER[mode]; }
  if (hearing?.talk) hearing.finish(false);
  // a recording's or a picture's path given in the box is added to the field, as a chip
  const v = input.value.trim();
  const kind = isRecording(v) ? 'recording' : roleIds.see && isPath(v, PICTURE) ? 'photo' : null;
  if (kind) {
    input.value = '';
    return setAdded({ kind, path: v, name: fileName(v) });
  }
  showField();
});
// a screenshot pasted (Ctrl V) is added too, for the model that reads pictures
input.addEventListener('paste', e => {
  const f = [...(e.clipboardData?.files || [])].find(x => /^image\/(png|jpeg|gif|bmp)$/.test(x.type));
  if (!f) return;
  e.preventDefault();
  if (!roleIds.see) return foot('Not added', 'No model here reads pictures. Choose one in Models.');
  if (f.size > 20 * 2 ** 20) return foot('Not added', 'That picture is too big: 20 MB at most.');
  const r = new FileReader();
  r.onload = () => setAdded({ kind: 'photo', name: 'Screenshot', data: r.result });
  r.readAsDataURL(f);
});

/* the field says what Enter will do, and with which model: Draw lit or not, Send's label, and the
   footer's line. Tab (with words in the box), Alt+Enter or Draw flips it; Shift+Enter is a new line */
let flip = null;             // { from: what was guessed, to: what the person chose instead }
let who = {};                // the model that answers: { ask }, its name from roles()
let drawsWith = null;        // the drawing model's name, from models(); drawing is not a role
let drawsId = null;          // and its id
let roleIds = {};            // the model for each role (talk, see, listen), by id
let toolsHere = {};          // the tools that work here, by id: { works, who, why }, from tools_available()
let toldTalkOver = false;     // the talk_over line is said once a session
let canHere = {};            // what this computer cannot do, by field: the one line shown instead (none: it works), from can()
function enterDoes() {
  const t = input.value.trim();
  if (!t) return mode;
  const g = guess(t, mode).mode;
  if (flip && flip.from !== g) flip = null;
  return flip ? flip.to : g;
}
function showField() {
  // a "/" word that names a tool picks from the menu: it is not words to send
  const typed = slashing ? '' : input.value.trim(), does = added ? 'ask' : pc.isOpen ? 'computer' : browse.isOpen ? 'browse' : docs.count ? 'documents' : enterDoes();
  drawBtn.setAttribute('aria-pressed', String(does === 'draw'));
  // a chip takes the tools' place
  drawBtn.hidden = !!canHere.draw || !!added || does === 'documents' || does === 'computer' || does === 'browse';
  docsBtn.hidden = drawBtn.hidden || !toolsHere.documents?.works;
  pcBtn.hidden = drawBtn.hidden || !toolsHere.computer?.works;
  sendBtn.disabled = !typed && !added;
  const named = id => (id ? nameOf(id) : '');
  const job = added?.kind || (!typed && adding) || does;
  const reads = toolsHere.documents?.who, looks = toolsHere.computer?.who, browses = toolsHere.browse?.who;
  const [id, line, act] = {
    computer: [looks, `${named(looks) || 'Wilco'} looks at ${pc.yours ? 'your screen' : 'the private desk'}`, looks ? `Ask ${named(looks)}` : 'Ask'],
    browse: [browses, `${named(browses) || 'Wilco'} browses ${canHere.private_desk ? 'in the background' : 'on the private desk'}`, browses ? `Ask ${named(browses)}` : 'Ask'],
    documents: [reads, `${named(reads) || 'Wilco'} reads them, slow and careful`, reads ? `Ask ${named(reads)}` : 'Ask'],
    recording: [roleIds.listen, `${named(roleIds.listen) || 'Wilco'} writes it out`, 'Write it out'],
    photo: [roleIds.see, `${named(roleIds.see)} looks at it`, `Ask ${named(roleIds.see)}`],
    draw: [drawsId, drawsWith ? `${drawsWith} draws it` : 'Ready to draw', drawsWith ? `Draw it with ${drawsWith}` : 'Draw it'],
    speak: [roleIds.talk, who.ask ? `${who.ask} ready` : 'Ready', 'Read it aloud'],
    ask: [roleIds.talk, who.ask ? `${who.ask} ready` : 'Ready', who.ask ? `Ask ${who.ask}` : 'Ask'],
  }[job];
  tip(sendBtn, act, 'Enter', 'end');
  // who: the crew's small face, else the wing
  const c = crewOf(id), face = readyEl.querySelector('.face');
  face.hidden = !c.small;
  if (c.small) face.src = c.small;
  readyEl.querySelector('.disc').hidden = !!c.small;
  readyEl.querySelector('.line').textContent = line;
}
function flipHint() {
  const t = input.value.trim(), to = enterDoes() === 'draw' ? 'ask' : 'draw';
  if (to === 'draw' && canHere.draw) return foot('Not here', canHere.draw);
  if (!t) return pickMode(to);
  const g = guess(t, mode).mode;
  flip = g === to ? null : { from: g, to };
  showField();
}
drawBtn.addEventListener('click', () => {
  flipHint();
  input.focus();
});
input.addEventListener('keydown', e => {
  // the menu's own keys first: arrows, Enter, Esc (which closes only the menu)
  if (tools.key(e)) return e.stopPropagation();
  if (e.key === 'Enter' && e.altKey) { e.preventDefault(); return flipHint(); }
  if (e.key === 'Tab' && !e.shiftKey && !e.ctrlKey && !e.altKey && input.value.trim()) { e.preventDefault(); return flipHint(); }
  // from the empty field, Tab moves to the approval waiting, onto Do it
  const waiting = !e.shiftKey && !e.ctrlKey && !e.altKey && current && !current.done && current.trail.asking()?.querySelector('button');
  if (e.key === 'Tab' && waiting) { e.preventDefault(); return waiting.focus(); }
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); $('.ask').requestSubmit(); }
});
/* who answers (roles(), the talk role) and who draws (models()); the header's picker names the one that answers */
/* the person's own names, faces and lines; read at the start and whenever the panel is shown again.
   shortcut: items already drawn keep their old face until redrawn; fine while a look changes rarely */
const readLooks = () => invoke('looks').then(v => { setLooks(v); return whoDoesIt(); }).catch(() => {});
async function whoDoesIt() {
  const [r, m, , c] = await Promise.all([invoke('roles').catch(() => null), invoke('models').catch(() => null), readTools(), invoke('can').catch(() => null)]);
  // no answer: everything works, as on Linux
  canHere = c || {};
  pc.can(canHere);
  for (const el of [$('#mic'), $('#voice'), $('[data-job=talk]').parentElement]) el.hidden = !!canHere.voice;
  $('[data-job=draw]').parentElement.hidden = !!canHere.draw;
  roleIds = Object.fromEntries((r?.roles || []).map(x => [x.role, x.current]));
  const talk = roleIds.talk;
  who = { ask: talk && nameOf(talk) };
  drawsId = (m || []).find(x => x.roles?.includes('draw'))?.id || null;
  drawsWith = drawsId && nameOf(drawsId);
  showPicker();
  showField();
}
/* the tools that work here */
let toolsAsked = 0, toolsFailed = false;
async function readTools() {
  const n = ++toolsAsked, t = await invoke('tools_available').catch(() => null);
  // an older answer that comes back late never overwrites a newer one
  if (n === toolsAsked) { toolsFailed = !t; toolsHere = Object.fromEntries((t || []).map(x => [x.id, x])); }
}
/* /code before the tool list is in: still coming says so; after a failed read, this /code reads again */
async function codeLater(task, q) {
  const retry = toolsFailed, read = readTools();
  if (retry) await read;
  if (toolsHere.code) return sendCode(task, q);
  if (toolsFailed) return foot('Not done', 'Could not check the tools. Try again.');
  foot('Getting ready', 'Give the task once it is');
}
/* the header's picker: who answers, or while a documents tray is open, who reads them (s12 frame C) */
function showPicker() {
  const id = (!$('.tray').hidden && toolsHere.documents?.who) || roleIds.talk, name = id && nameOf(id);
  pickBtn.hidden = !name;
  const c = crewOf(id), face = document.createElement('img');
  face.className = 'face';
  face.alt = '';
  if (c.small) face.src = c.small;
  pickBtn.replaceChildren(...(c.small ? [face] : []), name || '', ic('chev', 'down'));
}
// every way a tray opens, closes or gives way to another (its x, Esc, a send, New) changes it;
// so does what Enter does: with the desk's tray open, it gives the task
new MutationObserver(() => { showPicker(); showField(); }).observe($('.tray'), { attributes: true, attributeFilter: ['hidden'], childList: true });
const docs = setupDocuments({ invoke, Channel, tell: e => foot('Not done', e), onChange: () => held() });
const pc = setupComputer({ invoke, tell: e => foot('Not done', e), onStop: () => $('#stop').click(), onChange: () => showField(),
  // the card is the newest thing: once the trail has drawn it (pieces reach the tray first) the
  // sheet goes to its end, and again once the card's crop has loaded
  onAsk: () => setTimeout(() => { toNewest(); current?.trail.asking()?.querySelector('img')?.addEventListener('load', toNewest, { once: true }); }) });
const browse = setupBrowse({ invoke, tell: e => foot('Not done', e), onStop: () => $('#stop').click(), Channel, onGot: () => readTools() });
// `wilco desk stop` (the wing's menu) ended the desk
window.__TAURI__.event?.listen('desk', () => pc.refresh());
// the light, at load and whenever Settings in the full app changes it
invoke('light').then(useLight, () => useLight());
window.__TAURI__.event?.listen('light', e => useLight(e.payload));
/* the field's chip: what the conversation holds, with one x for all of it */
function held() {
  const n = (k, w) => (k ? `${k} ${w}${k === 1 ? '' : 's'}` : '');
  setChip(n(docs.count, 'document') || null, () => docs.removeAll(), 'doc');
  showField();
}
showField();

/* "read this aloud": the words after it, or the newest answer */
function readThis(text) {
  const last = text || aloud.dataset.words || [...past.querySelectorAll('.aloud')].at(-1)?.dataset.words;
  if (!last) return foot('Nothing to read', 'Ask something first, or give the words after "read this aloud"');
  readAloud(last, !text, null);
}

/* a recording's words written down; they stay plain text */
let hearing = null;          // the recording being written down, or the question being heard
let closing = null;          // a turn under the voice thrown away, until the app says its recording ended
let waitingFile = null;      // a recording given before the engine was ready
const fileName = p => {
  const name = p.replace(/['"]$/, '').split('/').pop();
  try { return p.includes('file://') ? decodeURIComponent(name) : name; } catch { return name; }
};
function hear(path) {
  if (status.kind !== 'Ready') {
    archive();
    waitingFile = path;
    pending = null;  // the newest request wins
    asked.textContent = fileName(path);
    answer.textContent = '';
    show('waiting');
    return foot('Getting ready', 'Your recording goes in as soon as it is');
  }
  waitingFile = null;
  writeDown(fileName(path), 'listen_file', { path });
}

// `mic` only for the microphone check (WILCO_SELFTEST=record): the panel's microphone is Talk
function writeDown(title, command, args, mic = false) {
  archive();
  anchor = 'start';
  const me = { done: false, recording: false, mic, clock: null };
  hearing = me;
  pending = null;
  shelf.hide();
  clearTrace();
  asked.textContent = title;
  answer.textContent = '';
  const trail = makeTrail(trailEl, doneEl);
  speaker(whoEl, roleIds.listen, 'Listening');
  trail.step('listen', mic ? { text: 'Listening to the microphone', doneText: 'Listened to the microphone' } : { name: title });
  show('asking');
  busy('listen', true);
  foot('Writing down', mic ? 'Opening the microphone' : title);
  const stopClock = () => { clearInterval(me.clock); me.recording = false; };
  const end = (text, error) => {
    if (me.done || me !== hearing) return;
    me.done = true;
    stopClock();
    if (selftest === 'listening') {
      invoke('selftest_step', { step: error ? `Failed ${error}` : `Done ${text}` });
      setTimeout(() => invoke('selftest_step', { step: 'quit' }), 3000);
    }
    hearing = null;
    busy('listen', false);
    trail.end(error === 'Stopped.' ? null : error);
    show('answered');
    if (error) return foot('Not written down', error);
    answer.textContent = text || '';
    foot('Written down', text ? title : 'No speech was heard in it.');
  };
  me.finish = keep => {
    if (!me.recording) return;
    stopClock();
    invoke('finish_record', { keep });
  };
  const on = new Channel();
  on.onmessage = p => {
    if (me !== hearing) return;
    if (p.kind === 'Recording') {
      me.recording = true;
      const t0 = Date.now();
      me.clock = setInterval(() => foot('Recording', `${Math.floor((Date.now() - t0) / 1000)} s`), 250);
      return;
    }
    if (p.kind === 'Piece') {
      stopClock();
      if (selftest === 'listening') invoke('selftest_step', { step: `piece ${p.done} of ${p.total}` });
      return foot('Writing down', `${title}, piece ${p.done} of ${p.total}`);
    }
    end(p.text, p.kind === 'Failed' ? p.text : null);
  };
  invoke(command, { ...args, on }).catch(e => end(null, String(e)));
}

/* the voice: the round button (and Ctrl+Space) talks it through out loud, hands free; the
   microphone types what is said into the field, unless a spoken conversation is going on */
const micBtn = $('#mic');
let voiceTurn = null;        // the answer being said out loud
let handsFree = false;       // a spoken conversation: listen again when the answer has been said
function setTalk(s) {
  if (s) card.dataset.talk = s; else delete card.dataset.talk;
  micBtn.setAttribute('aria-pressed', String(s === 'listening'));
  hearEl.hidden = s !== 'listening';
  if (s === 'listening') { heardEl.textContent = ''; hearTime.textContent = '0:00'; }
  liveNow();
  callNow();
}
// while the answer is said: how to cut in, once the microphone listens under it
function speakingFoot(model) {
  foot('Speaking', hearing?.overVoice && hearing.recording ? 'Talk over it to cut in' : model);
}
function talkPress() {
  // pressed while the answer is said: it stops, and the turn listening under it is the next
  if (hearing?.overVoice) {
    invoke('stop');
    cutIn(true);
    return hearing.live();
  }
  if (hearing?.talk) return hearing.finish(true);  // pressed again: that was the question
  if (hearing) return;
  if (status.kind !== 'Ready') return foot('Getting ready', 'Talk once it is');
  // barge in: whatever is being written or said stops, and it listens
  if (reading) quiet();
  if ((current && !current.done) || voiceTurn) {
    invoke('stop');
    if (current && !current.done) { current.stopped = true; finish(current, null); }
    voiceTurn = null;
    busy('speak', false);
  }
  listenTurn(false);
}
/* Talk out loud: a call with the crew member who answers, on the hands-free loop; it goes on until
   hung up, or until the loop ends by itself (nothing heard, a failed answer), which says why in the footer */
const call = setupCall(card, $('.call'), { mute: muteCall, hangUp, reduce, tell: c => invoke('call_state', c) });
call.onview = () => liveNow();
function startCall() {
  if (canHere.voice) return foot('Not here', canHere.voice);
  if (call.open || hearing) return talkPress();
  if (status.kind !== 'Ready') return foot('Getting ready', 'Talk once it is');
  call.start(roleIds.talk);
  // a call is the plain answer: the documents job needs typed words
  if (docs.count) call.note('Talk answers without the documents. Type to ask about them.');
  callNo++;
  handsFree = true;
  // the last turn under the voice is still ending: the call listens once it has
  if (closing) return callNow();
  talkPress();
  // where only headphones let a turn cut in, the first Talk of a session says so
  if (canHere.talk_over && !toldTalkOver) {
    toldTalkOver = true;
    foot('Talk', canHere.talk_over);
  }
}
// what the call is doing, in a word; checked once the moment's own changes are done (a heard
// question is asked right after the listening ends), so a call between turns is never idle
function callNow() {
  queueMicrotask(() => {
    if (!call.open) return;
    const t = card.dataset.talk;
    if (t !== 'listening') call.note();
    const muted = call.muted && t !== 'speaking' && t !== 'hearing' && !(current && !current.done);
    call.say(t === 'listening' ? "Go ahead, I'm listening" : t === 'speaking' ? 'Speaking' : muted ? 'Muted' : 'Thinking', muted);
    const idle = !hearing && !closing && !voiceTurn && !reading && !later.length && !(current && !current.done);
    if (idle && !call.muted) hangUp();
  });
}
// muted: the turn listening is thrown away and nothing listens until unmuted; the call goes on
function muteCall(on) {
  if (on && hearing?.talk) hearing.finish(false);
  handsFree = true;            // finish(false) ends hands-free; a muted call still goes on
  if (!on) listenAgain(!!voiceTurn?.speaking);
  callNow();
}
function hangUp() {
  if (!call.open) return;
  handsFree = false;
  if (hearing?.talk) hearing.finish(false);
  if (reading) quiet();
  if (voiceTurn || (current && !current.done)) invoke('stop');
  cutIn();
  leaveCall();
  setTalk(null);
  input.focus();
}
// the call over: its turns on the sheet become one card, kept with the conversation; what was
// said stays in what the model is told, so a typed question can build on it
let callNo = 0;
function leaveCall() {
  const c = call.end();
  if (!c) return false;
  liveNow();
  if (!c.turns.length) return true;
  if (turn.dataset.call === String(callNo)) archive();
  const mine = past.querySelectorAll(`.turn[data-call="${callNo}"]`);
  const box = callCard(c, {
    open: () => invoke('open_sheets', { view: 'sessions', ...(box.dataset.sheet && { sheet: box.dataset.sheet }) }).catch(e => foot('Not opened', String(e))),
    copy: t => navigator.clipboard.writeText(t).catch(() => foot('Not copied', 'The clipboard would not take it')),
  });
  if (mine[0]) mine[0].before(box); else past.append(box);
  for (const m of mine) m.remove();
  invoke('keep_call_sheet', { call: c }).then(id => { if (id) box.dataset.sheet = id; }, () => {});
  return true;
}
// outside a call the microphone only dictates; a reading stops for it
function micPress() {
  if (canHere.voice) return foot('Not here', canHere.voice);
  if (hearing) return talkPress();
  if (status.kind !== 'Ready') return foot('Getting ready', 'Talk once it is');
  if (reading) quiet();
  listenTurn(false, false, '', true);
}
// like a phone call; never over a picture, a reading, or anything else listening
// while a picture is drawn too: what is asked then waits for it, and one waiting is enough
function listenAgain(overVoice = false, note = '') {
  if (handsFree && !call.muted && !hearing && !closing && !reading && !later.length && card.dataset.view === 'ask') listenTurn(true, overVoice, note);
}
// only what was said out loud stays in what the model is told
const told = said => `${said.trim()}…`;
// the answer being said stops: the person cut in (`byYou`), or hung up; its line keeps only what was said
function cutIn(byYou = false) {
  const me = voiceTurn;
  if (me?.line) {
    me.said = me.line.cut(byYou ? `You cut in at ${call.clock()}` : '');
    if (me.msg) me.msg[1] = told(me.said);
    if (byYou) call.note(`${nameOf(me.model || roleIds.talk)} stopped to hear you`);
  }
  if (current && !current.done) { current.stopped = true; finish(current, null); }
  voiceTurn = null;
  busy('speak', false);
}
// `overVoice`: opened while the answer is said, out of sight until the voice ends or is cut into
// `note`: said in the footer for the first moments ("Didn't catch that")
// `dictate`: what is said is typed into the field, not asked
function listenTurn(again, overVoice = false, note = '', dictate = false) {
  const me = { talk: true, again, overVoice, dictate, done: false, recording: false, cancelled: false, clock: null };
  hearing = me;
  pending = waitingFile = null;
  shelf.hide();
  const clock = () => {
    if (me.clock || !me.recording || me.overVoice) return;
    const t0 = Date.now();
    const tick = () => {
      const s = Math.floor((Date.now() - t0) / 1000);
      const m = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
      hearTime.textContent = m;
      foot('Listening', note && s < 3 ? note : m);
    };
    tick();
    me.clock = setInterval(tick, 250);
    if (selftest === 'talking') invoke('selftest_step', { step: 'recording' });
  };
  me.live = () => {
    me.overVoice = false;
    if (call.open && !dictate && !me.line) me.line = call.you();
    busy('listen', true);
    setTalk('listening');
    foot('Listening', note || (again ? 'Say the next question' : 'Opening the microphone'));
    clock();
  };
  if (!overVoice) me.live();
  const still = () => { clearInterval(me.clock); me.recording = false; card.style.removeProperty('--level'); };
  const end = (text, error, sure = 1) => {
    if (me.done || me !== hearing) return;
    me.done = true;
    still();
    hearing = null;
    busy('listen', false);
    if (card.dataset.talk !== 'speaking') setTalk(null);
    const quit = () => selftest === 'talking' && setTimeout(() => invoke('selftest_step', { step: 'quit' }), 1000);
    if (selftest === 'talking') invoke('selftest_step', { step: error ? `Failed ${error}` : `heard ${text} (sure ${sure.toFixed(2)})` });
    if (me.cancelled) { me.line?.drop(); quit(); foot('Ready'); return listenAgain(); }
    // not speech: noise the speech model made words of, or heard right after the answer and unsure;
    // never asked, and it listens once more
    if (error || !text || (again && sure < UNSURE)) me.line?.drop();
    if (error === "Didn't catch that." || (text && again && sure < UNSURE)) {
      if (selftest === 'talking' && !error) invoke('selftest_step', { step: `ignored ${text}` });
      if (handsFree && ++misses < 2) return listenAgain(false, "Didn't catch that. Say it again");
      handsFree = false;
      misses = 0;
      quit();
      return foot("Didn't catch that", 'So the microphone is off');
    }
    if (error || !text) {
      handsFree = false;
      quit();
      if (again && (!text || error === 'Nothing was heard.')) return foot('Ready', 'Nothing heard, so the microphone is off');
      return foot('Not heard', error || 'No speech was heard.');
    }
    misses = 0;
    if (me.dictate) {
      input.value = [input.value.trim(), text].filter(Boolean).join(' ');
      showField();
      input.focus();
      return foot('Ready');
    }
    heardEl.textContent = text;
    me.line?.heard(text);
    // what is said in a call is asked of the talk model: never drawn, whatever Draw or the guess says
    // (Draw is left as it was, for after the call); only "read this aloud" reads
    const g = guess(text);
    if (g.mode === 'speak') {
      handsFree = call.open;   // a call listens on after the reading
      return readThis(g.text);
    }
    handsFree = true;
    if (drawing.active) return wait(text, true);
    send(text, true);
  };
  me.finish = keep => {
    // what was heard under the voice is the room and the voice: ending it cuts in instead
    if (keep && me.overVoice) return talkPress();
    if (keep) {
      if (!me.recording) return;
      still();
      setTalk('hearing');
      foot('Listening', 'Writing down what you said');
      return invoke('finish_record', { keep: true });
    }
    me.cancelled = true;
    handsFree = false;
    still();
    // one under the voice goes quietly and at once: the answer is still being said
    if (me.overVoice) {
      me.done = true;
      hearing = null;
      closing = me;
    } else {
      setTalk(null);
      foot('Ready');
    }
    invoke('finish_record', { keep: false });
  };
  const on = new Channel();
  // the thrown-away turn under the voice has ended: the microphone is free, and a call listens on
  const closed = () => {
    if (me !== closing) return;
    closing = null;
    listenAgain(!!voiceTurn?.speaking);
    callNow();
  };
  on.onmessage = p => {
    if (me === closing && (p.kind === 'Done' || p.kind === 'Failed')) return closed();
    if (me !== hearing) return;
    if (p.kind === 'Waiting') return foot('Listening', p.text);
    if (p.kind === 'Recording') {
      if (me.cancelled) return;
      me.recording = true;
      // the microphone opens under the voice only where the person can be told from it
      if (me.overVoice) return speakingFoot(current?.model || '');
      return clock();
    }
    if (p.kind === 'CutIn') {
      cutIn(true);
      if (selftest === 'talking') invoke('selftest_step', { step: `cut in ${Date.now() / 1000}` });
      return me.overVoice && me.live();
    }
    if (p.kind === 'Level') {
      me.line?.level(p.level);
      live.level(p.level);
      return card.style.setProperty('--level', p.level.toFixed(2));
    }
    if (p.kind === 'Piece') {
      me.line?.over();
      still();
      setTalk('hearing');
      return foot('Listening', 'Writing down what you said');
    }
    end(p.kind === 'Done' ? p.text : null, p.kind === 'Failed' ? p.text : null, p.sure ?? 1);
  };
  invoke('record', { on, talk: true }).catch(e => { closed(); end(null, String(e)); });
}
micBtn.addEventListener('click', micPress);
$('#voice').addEventListener('click', startCall);

/* Read aloud: an answer said when asked for; pressed again, it stops */
let reading = null;          // { btn } for the words being read
function setAloud(btn, on) {
  if (!btn) return;
  btn.setAttribute('aria-pressed', String(on));
  btn.querySelector('span').textContent = on ? 'Stop reading' : 'Read aloud';
}
function quiet() {
  invoke('stop_speaking');
  setAloud(reading.btn, false);
  reading = null;
  busy('speak', false);
  setTalk(null);
}
function readAloud(text, isAnswer, btn) {
  if (reading) setAloud(reading.btn, false);
  if (voiceTurn) { voiceTurn = null; handsFree = false; }   // the new reading takes the voice's place
  const me = { btn };
  reading = me;
  setAloud(btn, true);
  busy('speak', true);
  setTalk('speaking');
  foot('Reading aloud', 'Getting the voice ready');
  const end = error => {
    if (me !== reading) return;
    reading = null;
    setAloud(me.btn, false);
    busy('speak', false);
    setTalk(null);
    if (call.open) listenAgain();
    if (error === 'Stopped.') foot('Stopped');
    else if (error) foot('Not said', error);
    else foot('Read aloud');
    if (selftest === 'speaking') {
      invoke('selftest_step', { step: error ? `Failed ${error}` : 'Done' });
      setTimeout(() => invoke('selftest_step', { step: 'quit' }), 3000);
    }
  };
  const on = new Channel();
  on.onmessage = p => {
    if (me !== reading) return;
    if (p.kind === 'Level') return live.level(p.level);
    if (p.kind === 'Waiting') return foot('Reading aloud', p.text);
    if (p.kind === 'Speaking') return foot('Reading aloud');
    end(p.kind === 'Failed' ? p.text : null);
  };
  invoke('say', { text, answer: isAnswer, on }).catch(e => end(String(e)));
}
sheet.addEventListener('click', e => {
  if (onTrailClick(e)) return;
  const c = e.target.closest('.cite');
  if (c) return docs.show(c);
  const cp = e.target.closest('.copy');
  if (cp) return navigator.clipboard.writeText(cp.parentElement.querySelector('.aloud').dataset.words || '').catch(() => foot('Not copied', 'The clipboard would not take it'));
  const btn = e.target.closest('.aloud');
  if (!btn) return;
  if (reading?.btn === btn) return invoke('stop_speaking');
  if (hearing) return;
  readAloud(btn.dataset.words, true, btn);
});

// Again: the same question asked once more; the old turn stays on the sheet, but not in what the model is told
$('#again').addEventListener('click', () => {
  if (card.dataset.state !== 'answered' || !lastAsk || (current && !current.done)) return;
  if (lastWords) messages.splice(-2);
  send(...lastAsk);
});

// a file dropped anywhere on the panel
window.__TAURI__.event?.listen('tauri://drag-drop', e => {
  const path = e.payload?.paths?.[0];
  if (!path || card.dataset.state === 'asking' || drawing.active || hearing) return;
  // documents are read into the conversation, in their tray
  const papers = e.payload.paths.filter(p => DOC.test(p));
  if (papers.length) {
    if (papers.length < e.payload.paths.length) foot('Not all added', 'Only the documents were added. Drop the others on their own.');
    return docs.add(papers);
  }
  // a name that is not UTF-8 arrives with its unreadable letters replaced, so that file cannot be found
  if (path.includes('\uFFFD')) return foot('Not written down', 'This file\'s name has letters that cannot be read. Rename it and drop it again.');
  // a picture waits in the field for the question about it; anything else is written down
  if (roleIds.see && PICTURE.test(path)) return setAdded({ kind: 'photo', path, name: fileName(path) });
  hear(path);
});

// a fresh conversation: also the way out of one grown too long for the model
function putAwayConversation() {
  handsFree = false;
  // a turn still listening belongs to the conversation being put away
  if (hearing?.talk) hearing.finish(false);
  if (voiceTurn) invoke('stop_speaking');
  if (reading) quiet();
  drawing.stop();
  drawing.clear();
  pending = waitingFile = null;
  setAdded(null);
  messages = [];
  docs.clear();
  closeTray();
  later = [];
  showLater();
  past.replaceChildren();
  answer.textContent = '';
  asked.textContent = '';
  by.textContent = '';
  resetActs();
}
$('#fresh').addEventListener('click', () => {
  putAwayConversation();
  // the documents it held go with it; Go on and Again send the first question alone and keep them
  // asked again once the backend has let the page go: only then may Use this computer come back
  invoke('new_conversation').catch(() => {}).then(readTools).then(showField);
  show('rest');
  foot('Ready');
  input.focus();
});
/* Sessions' Go on: the conversation goes on here, its turns and the documents it read (the backend holds them again) */
async function goOn(id) {
  let s;
  try { s = await invoke('reopen_sheet', { id }); } catch (e) { return foot('Not opened', String(e)); }
  putAwayConversation();
  // questions and answers only (a picture is not words to send), from a question on, short enough
  // that send's own cut (the next question included) never takes it
  const said = s.turns.filter(([r]) => r === 'user' || r === 'assistant').map(([r, t]) => [r, t]);
  const from = said.findIndex(([r], i) => r === 'user' && i >= said.length - (MAX_TURNS - 1) * 2);
  messages = from < 0 ? [] : said.slice(from);
  for (let i = 0; i < said.length; i++) {
    if (said[i][0] !== 'user') continue;
    const t = document.createElement('div'), q = document.createElement('p'), a = document.createElement('div');
    t.className = 'turn was said';
    q.className = 'q';
    q.textContent = said[i][1];
    a.className = 'a';
    if (said[i + 1]?.[0] === 'assistant') a.append(render(said[i + 1][1]));
    t.append(q, a);
    past.append(t);
  }
  docs.reopened(s.attached || []);
  show('answered');
  foot('Going on', s.title);
  input.focus();
}

const shelf = setupModels({
  invoke, Channel, busy, foot,
  // the end-to-end check (WILCO_SELFTEST=load:<id>): load a real model, see it arrive, quit
  onChange: (id, state) => {
    if (selftest !== `loading:${id}`) return;
    invoke('selftest_step', { step: `state ${state.kind}` });
    if (state.kind === 'Loaded') {
      selftest = 'loaded';
      setTimeout(() => invoke('selftest_step', { step: 'quit' }), 3000);
    }
  },
  // WILCO_SELFTEST=get:<repo>: download it for real, then list the models once the engine is back
  onFetch: (repo, ev) => {
    if (selftest !== `getting:${repo}`) return;
    if (ev.kind === 'Progress') return;
    invoke('selftest_step', { step: `fetch ${ev.kind} ${ev.text || ''}` });
    selftest = ev.kind === 'Done' ? 'got' : 'asked';
    if (ev.kind !== 'Done') setTimeout(() => invoke('selftest_step', { step: 'quit' }), 1000);
  },
});
const pickPop = setupPick({ button: pickBtn, invoke, tell: e => foot('Not done', String(e)), onChange: () => whoDoesIt() });
const machine = setupMachine({ button: $('#models'), invoke, Channel, tell: e => foot('Not done', String(e)), onJobs: () => shelf.show() });
const openApp = view => invoke('open_sheets', view && { view }).catch(e => foot('Not opened', String(e)));
$('#sheets').addEventListener('click', () => openApp('sessions'));
todayList.addEventListener('click', e => { if (e.target.closest('.row')) openApp('sessions'); });
$('.jobs').addEventListener('click', e => {
  const job = e.target.closest('.job')?.dataset.job;
  if (!job) return;
  adding = null;
  input.placeholder = PLACEHOLDER[mode];
  if (job === 'talk') return startCall();
  if (job === 'draw') pickMode('draw');
  if (job === 'write') startAdding('recording');
  input.focus();
});

/* "+" and "/": one menu of what can be added and what Wilco can do; only what works here */
// a tool the backend says does not work here keeps its row, saying why, and opens nothing (Add a model, when that is the fix)
const toolRow = (id, row) => {
  const t = toolsHere[id];
  const fix = t?.fix === 'add_model' ? { label: 'Add a model', act: () => openApp('models/add') }
    : t?.fix === 'get_browser' ? { label: 'Get a browser', act: () => browse.getBrowser() } : null;
  return !t ? [] : t.works ? [row] : [{ ...row, who: t.why, off: true, fix }];
};
const tools = setupTools({
  menu: $('#tools'), input,
  items: () => [
    ...(roleIds.see ? [{ id: 'photo', group: 'Add', icon: 'img', name: 'Photo or screenshot', who: `${nameOf(roleIds.see)} looks at it`, key: 'Ctrl V', word: 'photo' }] : []),
    ...toolRow('documents', { id: 'documents', group: 'Add', icon: 'doc', name: 'Document', who: 'PDF, text, notes', key: '/doc', word: 'doc' }),
    { id: 'recording', group: 'Add', icon: 'ear', name: 'Recording to write out', who: `${roleIds.listen ? nameOf(roleIds.listen) : 'Wilco'} writes every word`, key: '/rec', word: 'rec' },
    { id: 'draw', group: 'Do', icon: 'brush', name: 'Draw', ...canHere.draw ? { who: canHere.draw, off: true } : { who: `${drawsWith || 'Wilco'} paints what you describe`, key: 'Tab' }, word: 'draw' },
    ...toolRow('computer', { id: 'computer', group: 'Do', icon: 'monitor', name: 'Use this computer', who: 'Looks, asks before it acts', key: '/pc', word: 'pc' }),
    ...toolRow('browse', { id: 'browse', group: 'Do', icon: 'compass', name: 'Browse', who: toolsHere.browse?.who ? nameOf(toolsHere.browse.who) : 'Wilco', key: '/browse', word: 'browse' }),
    ...(toolsHere.code?.works ? [{ id: 'code', group: 'Do', icon: 'term', name: 'Code in a project', who: `${nameOf(toolsHere.code.who)} works in ${toolsHere.code.place ?? 'the project you open in the workshop'}`, key: '/code', word: 'code' }] : []),
    ...canHere.voice ? [] : [{ id: 'talk', group: 'Do', icon: 'wave', name: 'Talk out loud', who: 'Say it, hear the answer', key: 'Ctrl Space', word: 'talk' }],
  ],
  onToggle: on => {
    addBtn.setAttribute('aria-expanded', String(on));
    slashing = on && input.value.startsWith('/');
    showField();
  },
  onPick: id => {
    if (id === 'talk') return startCall();
    if (id === 'documents') docs.open();
    else if (id === 'computer') pc.open();
    else if (id === 'browse') browse.open();
    else if (id === 'code') { input.value = '/code '; showField(); }
    else if (id === 'draw') { if (enterDoes() !== 'draw') flipHint(); }
    else startAdding(id);
    input.focus();
  },
});
addBtn.addEventListener('click', () => {
  if (!tools.close()) tools.open();
  input.focus();
});
docsBtn.addEventListener('click', () => { docs.open(); input.focus(); });
pcBtn.addEventListener('click', () => { pc.open(); input.focus(); });
$('#full').addEventListener('click', () => openApp());
togEl.append(ic('max'), 'Open the workshop');
togEl.addEventListener('click', () => openApp('workshop'));
const first = setupFirstRun({
  invoke, Channel, busy, foot,
  // the first-run check (WILCO_SELFTEST=first): say the sheet is up and what it offers
  onShow: d => {
    if (selftest !== 'first') return;
    invoke('selftest_step', { step: `first ${d.starter.models.length} models ${d.starter.size} bytes, ${d.found.length} folders found` });
  },
});
// a choice made in Models may change who answers or draws
shelf.onBack = () => { input.focus(); whoDoesIt(); };

$('#stop').addEventListener('click', () => {
  handsFree = false;
  // a turn listening under the voice goes, and the voice with it
  const overVoice = hearing?.overVoice;
  if (hearing?.talk) {
    hearing.finish(false);
    if (!overVoice) return;
  }
  if (reading) return invoke('stop_speaking');
  if (voiceTurn) {
    // the app stops the voice with the words
    voiceTurn = null;
    busy('speak', false);
    setTalk(null);
    invoke('stop');
    if (current && !current.done) { current.stopped = true; finish(current, null); }
    return foot('Stopped', current?.model || '');
  }
  if (drawing.active) return drawing.stop();
  if (hearing?.recording) return hearing.finish(true);
  if (hearing) return invoke('stop_listen');
  if (!current) return;
  current.stopped = true;
  invoke('stop');
  finish(current, null);
});

/* closing: Esc, or a click anywhere outside the card */
// put away: a turn still listening is thrown away, and nothing listens again
// a question waiting for the picture goes too: nothing is asked or said with the panel hidden
// a call goes on hidden, hands-free: it ends only by Hang up, going quiet, or Quit
const putAway = () => { if (call.open) return; handsFree = false; later = []; showLater(); if (hearing?.talk) hearing.finish(false); };
const hide = () => { putAway(); invoke('hide_panel'); };
window.__TAURI__.event?.listen('panel-hidden', putAway);
// the wing's menu, `wilco talk`: the panel opens and listens, as the mic does. The app keeps the
// request until the page takes it, so one made before this page was loaded or ready still counts.
function pendingTalk() {
  if (status.kind !== 'Ready' || hearing) return;
  invoke('take_talk').then(t => { if (t && !hearing) startCall(); }).catch(() => {});
}
window.__TAURI__.event?.listen('talk-now', pendingTalk);
// an app on this computer drives the crew's browser (`wilco browse …`): its steps and cards in a
// turn of its own beside whatever the panel shows, answered here; hiding the panel says no in the
// app, Stop ends the session
let outsider = null;
window.__TAURI__.event?.listen('outside', e => {
  const p = e.payload;
  // the Browse tray shows the browser as the session leaves it, as it does for the crew's job
  if (p.kind === 'Begin' || p.kind === 'End') browse.refresh();
  else browse.onPiece(p);
  if (p.kind === 'Begin') {
    const el = document.createElement('div'), q = document.createElement('p'), pill = document.createElement('button'), ol = document.createElement('ol');
    el.className = 'turn was outside';
    el.dataset.live = '';
    q.className = 'q';
    q.textContent = `${p.caller} uses Browse`;
    pill.className = 'done';
    pill.type = 'button';
    ol.className = 'trail';
    el.append(q, pill, ol);
    past.append(el);
    outsider = { caller: p.caller, el, trail: makeTrail(ol, pill), using: `${p.caller} is using Browse. Stop ends it.` };
    return foot('Working', outsider.using);
  }
  const me = outsider;
  if (!me) return;
  // New took the sheet's turns away meanwhile: the session's own comes back
  if (!me.el.isConnected) past.append(me.el);
  if (p.kind === 'Step') return me.trail.step(p.tool, { key: p.id, text: p.text, doneText: p.done_text });
  if (p.kind === 'StepDone') return me.trail.close(p.id);
  if (p.kind === 'StepFailed') return me.trail.fail(p.id, p.text);
  if (p.kind === 'Answered') { foot('Working', me.using); return me.trail.answered(p.id); }
  if (p.kind === 'Approve') {
    foot('Waiting for you', me.using);
    me.trail.approve(p.id, p, yes => invoke('approve', { id: p.id, yes }).catch(err => foot('Not done', String(err))), me.caller);
    toNewest();
    // the Browse check: an outside app's open is let go, its click is not
    if (selftest === 'browse' && pcPrivate) {
      const box = me.trail.asking();
      invoke('selftest_step', { step: `outside card ${box?.getClientRects().length ? 'in sight' : 'out of sight'}` });
      return /wants to click/.test(p.what) ? sayNo(me, p) : approveCard(me, p);
    }
    return;
  }
  if (p.kind === 'End') {
    outsider = null;
    delete me.el.dataset.live;
    me.trail.end(null);
    foot('Done', p.text);
  }
});
$('#stop').addEventListener('click', () => { if (outsider) invoke('stop'); });
// the wing's menu, `wilco call mute|unmute|hangup`: the call's own buttons, panel open or not
window.__TAURI__.event?.listen('call', e => {
  if (e.payload === 'hangup') return hangUp();
  if (call.open && call.muted !== (e.payload === 'mute')) $('#mute').click();
});
// Sessions in the full app hands a session over: Go on with it, ask about a recording's words, or draw again
// (never through New: it would put away in the backend the conversation Go on just took up)
window.__TAURI__.event?.listen('pick-up', () => invoke('take_pick_up').then(p => {
  if (!p) return;
  if (p.how === 'go-on') return goOn(p.id);
  putAwayConversation();
  show('rest');
  input.focus();
  if (p.how === 'draw-again') return drawing.start(p.prompt, p.asked);
  messages = p.messages;
  foot('Ask about it', p.title);
}).catch(() => {}));
addEventListener('keydown', e => {
  // in a call, Esc only closes the panel and typing does nothing (a key on a call button is that button's)
  if (e.key === 'Escape' && call.open) return hide();
  if (call.open && e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey && !e.target.closest?.('button')) return e.preventDefault();
  if (e.key === 'Escape' && hearing?.talk && !hearing.overVoice) return hearing.finish(false);
  // listening in the field, Enter says that was the question (the words are not there to take it)
  if (e.key === 'Enter' && e.target !== input && card.dataset.talk === 'listening' && hearing?.talk) { e.preventDefault(); return hearing.finish(true); }
  // typing while it listens ends the hands-free conversation: the turn is thrown away, the key lands in the field
  if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey && e.target !== input && card.dataset.talk === 'listening' && hearing?.talk && !hearing.overVoice) {
    handsFree = false;
    hearing.finish(false);
    input.focus();
  }
  // while a job runs, Esc answers it (the desk's tray stays open)
  const working = current?.kind && !current.done;
  if (e.key === 'Escape' && !tools.close() && !(!working && closeTray()) && !pickPop.close() && !machine.close() && !shelf.back()) {
    if (working) return escJob();
    hide();
  }
  // a new conversation, whenever New is there to press
  if (e.ctrlKey && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'n' && $('#fresh').offsetParent) {
    e.preventDefault();
    $('#fresh').click();
  }
  if (e.code === 'Space' && e.ctrlKey && card.dataset.view === 'ask') {
    e.preventDefault();
    startCall();
  }
});
addEventListener('mousedown', e => {
  if (!card.contains(e.target)) return hide();
  if (!e.target.closest('#tools, #add')) tools.close();
});
// put away by the hotkey or `wilco toggle`, if the page is told
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) readLooks();
  if (selftest === 'talking') invoke('selftest_step', { step: `page ${document.hidden ? 'hidden' : 'shown'}` });
  if (selftest === 'code-ended' && document.hidden) selftest = 'code-away';
  if (selftest === 'code-away' && !document.hidden) { selftest = 'code-undone'; codeUndo(); }
  if (document.hidden) putAway();
});
readLooks();
// the window coming back gives the keys to the field, never to an approval (a habitual Enter would answer it)
addEventListener('focus', () => input.focus());

/* while a job runs, Esc answers an approval no, and twice in a row stops the job (the panel stays) */
const TWICE = 1500;
let lastEsc = 0;
function escJob() {
  const me = current, now = Date.now(), again = now - lastEsc < TWICE;
  lastEsc = again ? 0 : now;
  if (again) return $('#stop').click();
  me.trail.no();
  foot('Working', 'Press Esc again to stop');
  setTimeout(() => { if (lastEsc === now && me === current && !me.done) jobFoot(me); }, TWICE);
}
// a job's footer: waiting for the person, or working, with who does it
function jobFoot(me) {
  const who = me.model || roleIds.work;
  foot(me.waiting ? 'Waiting for you' : 'Working', me.shown = me.place ? `in ${me.place}, ${took(me.secs)}` : who ? nameOf(who) : '');
}

/* the live strands: listening, or speaking; thinking and writing show in the trail */
const liveEl = $('#live');
const live = setupLive(liveEl, card, reduce);
function liveNow() {
  const t = card.dataset.talk;
  // listening, the voice is the field itself; otherwise it sits above it
  // in a call, thinking has its own strand (the field leaves thinking to the trail); on the tape
  // it is the pen on the line where the answer will be
  const thinking = call.open && (t === 'hearing' || (current && !current.done) || voiceTurn);
  const tape = call.open && call.words, pen = tape && thinking && t !== 'speaking' && t !== 'listening' ? current?.line?.pen : null;
  const home = pen || (call.open ? $('.call .strands') : t === 'listening' ? $('.field') : $('.ask'));
  if (liveEl.parentNode !== home) {
    home.insertBefore(liveEl, call.open ? null : t === 'listening' ? home.firstChild : $('.field'));
    live.set(null);   // a new place: drawn again at its size
  }
  // on the tape the band stays flat while nobody talks and the pen is gone
  const m = t === 'listening' ? 'listen' : t === 'speaking' ? 'speak' : thinking && (!tape || pen) ? 'think' : null;
  live.set(m, !tape ? '' : pen ? 'pen' : 'wave');
}

/* the trace: each answer leaves its own pen drawing on the sheet */
const canvas = $('#trace');
const clearTrace = () => clear(canvas);
const drawTrace = (seed, animate) => trace(canvas, seed, animate && !reduce);
const saved = Number(localStorage.getItem('wilco.trace'));
drawTrace(saved || 1878, false);

/* used by the end-to-end check */
window.wilcoAsk = q => { input.value = q; $('.ask').requestSubmit(); };

input.focus();
placeCard(card, invoke);
// a page started again (a reload) must not leave a recording on that it cannot see
invoke('finish_record', { keep: false });
// nor a call the bar still shows
invoke('call_state', { who: null, muted: false });
invoke('selftest_step', { step: 'start' }).then(t => { selftest = t; })
  .finally(async () => {
    try { await poll(await invoke('status')); } catch { await poll({ kind: 'Failed', text: 'The app is not answering.' }); }
    watchNow(invoke, Channel, onNow);
  });
