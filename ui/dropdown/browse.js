// Browse in the panel: the crew's browser tray. Where it is (text only), the login it holds, the
// newest picture, the person's switch, Take over / Give back and Stop; a page's dialog and a request
// the browser holds while no step asks, both answered here by the person. Before a job: the login
// it starts with and Add a login; while the person signs in on the desk, Save this login and Cancel.
// Everything the browser or a page says is untrusted: text only; a picture only as a PNG or JPEG data URL.
import { ic } from './look/icons.js';
import { el } from './now.js';
import { closeTray, openTray, refit } from './trays.js';
import { pressed } from './trail.js';

const PICTURE = /^data:image\/(png|jpeg);base64,/;
const MODES = [['everything', 'Ask for everything'], ['risky', 'Ask for risky']];
// what refreshes the tray: a step ended, a card came, the job ended
const AFTER = new Set(['StepDone', 'StepFailed', 'Approve', 'Done', 'Failed']);

/** `tell(text)`: a command refused; `onStop()`: stop the job that runs; `onGot()`: the crew has a browser now. */
export function setupBrowse({ invoke, tell, onStop, Channel, onGot = () => {} }) {
  let v = null, needed = false, asked = 0, timer = 0;
  // when the dialog's and the held card's boxes appeared and last moved, for their buttons' click guard
  const spots = new Map();
  const box = el('div', 'browse'), address = el('p', 'address'), login = el('span', 'login'), seen = el('img', 'seen');
  const why = el('p', 'why'), dialog = el('div', 'dialog'), held = el('div', 'held'), mode = el('div', 'mode');
  const take = el('button', 'act take'), stop = el('button', 'act stop'), acts = el('div', 'acts');
  const where = el('div', 'where');
  // the saved logins: the pick for the next job, Add a login and its form; signing in; what they said
  const logins = el('div', 'logins'), noKey = el('p', 'nokey'), pick = el('select', 'pick');
  const addLogin = el('button', 'act add-login'), form = el('form', 'add');
  const site = el('input', 'site'), name = el('input', 'name'), go = el('button', 'act'), cancel = el('button', 'act cancel');
  const signing = el('div', 'signing'), signSay = el('p', 'say'), said = el('p', 'said');
  let list = [], keyless = '';
  take.type = stop.type = 'button';
  stop.append(ic('stop', 'act-stop'), el('span', '', 'Stop'));
  seen.alt = 'The page as the crew last saw it';
  seen.addEventListener('click', () => seen.classList.toggle('big'));
  const modes = MODES.map(([id, label]) => {
    const b = el('button', 'act', label);
    b.type = 'button';
    b.addEventListener('click', () => {
      if (v?.mode === id) return;
      act(invoke('browse_mode', { mode: id }));
    });
    mode.append(b);
    return [id, b];
  });
  mode.setAttribute('role', 'group');
  mode.setAttribute('aria-label', 'What the crew asks before');
  where.append(address, login);
  acts.append(take, stop);
  // the controls first, so a card coming in never slides under the pointer above them; the picture last
  box.append(where, why, acts, mode, logins, signing, said, dialog, held, seen);
  // a scroll or resize moves the cards as it happens (typing into a prompt scrolls the tray): noted then,
  // so a click well after it counts
  const note = () => { moved(dialog); moved(held); };
  addEventListener('scroll', note, true);
  addEventListener('resize', note);
  take.addEventListener('click', () => act(invoke(v?.taken && !v.paused ? 'browse_give_back' : 'browse_take_over')));

  pick.setAttribute('aria-label', 'Login for the next job');
  pick.addEventListener('change', () => act(invoke('browse_pick_login', { id: pick.value || null })));
  addLogin.type = go.type = cancel.type = 'button';
  go.type = 'submit';
  addLogin.append(ic('plus'), el('span', '', 'Add a login'));
  site.type = name.type = 'text';
  site.setAttribute('aria-label', 'Site');
  name.setAttribute('aria-label', 'Name');
  site.placeholder = 'Site, such as linia.ro';
  name.placeholder = 'Name, such as Linia (Ana)';
  site.autocomplete = name.autocomplete = 'off';
  go.append(ic('arrow'), el('span', '', 'Sign in'));
  cancel.append(ic('close'), el('span', '', 'Cancel'));
  const formRow = el('div', 'fix');
  formRow.append(go, cancel);
  form.append(site, name, formRow);
  form.hidden = noKey.hidden = signing.hidden = said.hidden = true;
  logins.append(noKey, pick, addLogin, form);
  said.setAttribute('aria-live', 'polite');
  const sayIt = t => { said.textContent = t; said.hidden = !t; refit(); };
  const showForm = on => { form.hidden = !on; addLogin.hidden = on || !!keyless; if (on) site.focus(); refit(); };
  addLogin.addEventListener('click', () => { sayIt(''); showForm(true); });
  cancel.addEventListener('click', () => showForm(false));
  form.addEventListener('submit', async e => {
    e.preventDefault();
    if (!site.value.trim() || !name.value.trim()) return sayIt('Write the site and a name for the login.');
    try {
      await invoke('login_add', { site: site.value.trim(), name: name.value.trim(), again: null });
      site.value = name.value = '';
      sayIt('');
      showForm(false);
    } catch (err) { sayIt(String(err)); }
    refresh();
  });
  const saveIt = el('button', 'act'), dropIt = el('button', 'act');
  saveIt.type = dropIt.type = 'button';
  saveIt.append(ic('check'), el('span', '', 'Save this login'));
  dropIt.append(ic('close'), el('span', '', 'Cancel'));
  const signRow = el('div', 'fix');
  signRow.append(saveIt, dropIt);
  signing.append(signSay, signRow);
  saveIt.addEventListener('click', async () => {
    try { sayIt(String(await invoke('login_save'))); } catch (err) { sayIt(String(err)); }
    readLogins();
    refresh();
  });
  dropIt.addEventListener('click', () => { sayIt(''); act(invoke('login_cancel')); });

  // the saved logins, read when the tray opens and after a save; without a keyring, why not
  async function readLogins() {
    try {
      const got = await invoke('logins');
      list = Array.isArray(got) ? got : [];
      keyless = '';
    } catch (err) { list = []; keyless = String(err); }
    drawLogins();
  }
  function drawLogins() {
    noKey.textContent = keyless;
    noKey.hidden = !keyless;
    pick.hidden = !!keyless;
    addLogin.hidden = !!keyless || !form.hidden;
    if (keyless) form.hidden = true;
    const opt = (value, text) => Object.assign(document.createElement('option'), { value, textContent: text });
    const usable = list.filter(l => l && typeof l.id === 'string' && l.crew === true);
    pick.replaceChildren(opt('', 'Signed out'), ...usable.map(l => opt(l.id, String(l.name ?? ''))));
    pick.dataset.pick = '';
    pickNow();
    refit();
  }
  // the view's pick, when it changes: the person's own choice in the list stands until then
  function pickNow() {
    const want = typeof v?.pick === 'string' ? v.pick : '';
    if (pick.dataset.pick === want && pick.options.length) return;
    pick.dataset.pick = want;
    pick.value = [...pick.options].some(o => o.value === want) ? want : '';
  }
  stop.addEventListener('click', () => { stop.hidden = true; onStop(); refresh(); });

  // a command, then the tray as it is after it
  function act(p) { p.catch(e => tell(String(e))).finally(refresh); }
  async function refresh() {
    const n = ++asked, got = await invoke('browse_view').catch(() => null);
    // an older answer that comes back late never overwrites a newer one
    if (n !== asked) return;
    if (got && typeof got === 'object') { v = got; paint(); }
    watch();
  }
  // read again about every second while the tray is open, or while the open browser is the person's
  // or idles after a job (a held request, a dialog or a popup then comes with no job piece)
  function watch() {
    if (timer || !(box.isConnected || (v?.browser && (v.taken || !v.running)))) return;
    timer = setTimeout(() => { timer = 0; refresh(); }, 1000);
  }
  // a box that moved counts as new: a press as it slides under the pointer is not an answer
  function moved(b) {
    const s = spots.get(b);
    if (!s || !b.isConnected || b.hidden) return;
    const r = b.getBoundingClientRect();
    if (r.top !== s.top || r.left !== s.left) Object.assign(s, { top: r.top, left: r.left, moved: Date.now() });
  }
  // an answer button in `b` (the dialog or the held card): only a deliberate click counts
  function guarded(b, label, icon, then) {
    const btn = el('button', 'act');
    btn.type = 'button';
    btn.append(...(icon ? [ic(icon)] : []), el('span', '', label));
    const ok = pressed(btn, () => { const s = spots.get(b); return Math.max(s.shown, s.moved); }, () => moved(b));
    btn.addEventListener('click', e => {
      if (ok(e)) return then();
      if (!b.querySelector('.again')) b.querySelector('.fix').append(el('span', 'again', 'Click again'));
    });
    return btn;
  }
  function paint() {
    address.textContent = typeof v.address === 'string' ? v.address : '';
    address.hidden = !address.textContent;
    login.textContent = typeof v.login === 'string' ? v.login : 'Signed out';
    login.hidden = !v.browser;
    const pic = typeof v.picture === 'string' && PICTURE.test(v.picture);
    if (pic) seen.src = v.picture;
    seen.hidden = !pic;
    for (const [id, b] of modes) b.setAttribute('aria-pressed', String(v.mode === id));
    // the person's own take over, or the page's pause (which leaves the page guarded until Take over)
    const mine = v.taken && !v.paused;
    take.replaceChildren(ic(mine ? 'undo' : 'hand'), el('span', '', mine ? 'Give back' : 'Take over'));
    take.hidden = !v.browser;
    stop.hidden = !v.running;
    // before a job: the login it starts with; while the person signs in, only that
    const host = typeof v.signing === 'string' ? v.signing : '';
    logins.hidden = !!v.running || !!host;
    signing.hidden = !host;
    signSay.textContent = host ? `Sign in to ${host} in the desk window. Wilco does not see what you type. Press Save this login when you are in.` : '';
    pickNow();
    why.textContent = v.paused && !v.dialog ? 'The page needs you. Take over to do it.' : mine ? 'You have the browser. Give it back when you are done.' : '';
    why.classList.toggle('needs', !!v.paused);
    why.hidden = !why.textContent;
    drawDialog(v.dialog);
    drawHeld(v.held);
    // something waits for the person: the tray comes up once for it
    const now = !!(v.paused || v.dialog || v.held);
    if (now && !needed) {
      if (!box.isConnected) open();
      if (v.paused && !v.dialog) take.focus();
    }
    needed = now;
    refit();
    moved(dialog);
    moved(held);
  }
  function drawDialog(d) {
    dialog.hidden = !d || typeof d.message !== 'string';
    if (dialog.hidden) return dialog.replaceChildren();
    if (dialog.dataset.message === d.message && dialog.dataset.kind === d.kind && dialog.childElementCount) return;
    dialog.dataset.message = d.message;
    dialog.dataset.kind = d.kind;
    const text = d.kind === 'prompt' ? el('input', 'text') : null, row = el('div', 'fix');
    if (text) { text.type = 'text'; text.setAttribute('aria-label', 'Your answer to the page'); }
    const answer = accept => () => {
      dialog.replaceChildren();
      dialog.hidden = true;
      act(invoke('browse_dialog', { accept, text: accept && text ? text.value : null }));
    };
    spots.set(dialog, { shown: Date.now(), moved: 0 });
    row.append(guarded(dialog, 'OK', null, answer(true)));
    if (d.kind !== 'alert') row.append(guarded(dialog, 'Cancel', null, answer(false)));
    dialog.replaceChildren(el('p', 'say', 'The page asks'), el('p', 'message', d.message), ...(text ? [text] : []), row);
  }
  // the held request's card: what, typed, note and rule as text; an always card says its own yes, red
  function drawHeld(p) {
    if (!p || typeof p.id !== 'string') return held.replaceChildren();
    if (held.dataset.id === p.id && held.childElementCount) return;
    held.dataset.id = p.id;
    const card = el('div', p.group === 'always' ? 'approve always' : 'approve');
    card.append(el('p', 'what', String(p.what ?? '')));
    if (p.typed != null) card.append(el('p', 'typed', String(p.typed)));
    if (p.note) card.append(el('p', 'note', String(p.note)));
    if (p.rule) card.append(el('p', 'rule', String(p.rule)));
    const row = el('div', 'fix');
    const answer = go => () => {
      held.replaceChildren();
      act(invoke('browse_held', { id: p.id, go }));
    };
    spots.set(held, { shown: Date.now(), moved: 0 });
    for (const [icon, label, go] of [['check', typeof p.yes === 'string' && p.yes ? p.yes : 'Let it go', true], ['close', 'Not this', false]]) {
      row.append(guarded(held, label, icon, answer(go)));
    }
    card.append(row);
    held.replaceChildren(card);
  }
  // no browser installed: nothing downloads before the person's Download it; the version and folder are the app's
  const getBox = el('div', 'get-browser'), getSay = el('p', 'say'), progress = el('p', 'progress');
  const getIt = el('button', 'act'), notNow = el('button', 'act'), stopGet = el('button', 'act'), getRow = el('div', 'fix');
  getIt.type = notNow.type = stopGet.type = 'button';
  getIt.append(ic('download'), el('span', '', 'Download it'));
  notNow.append(ic('close'), el('span', '', 'Not now'));
  stopGet.append(ic('stop', 'act-stop'), el('span', '', 'Stop'));
  getRow.append(getIt, notNow, stopGet);
  getBox.append(getSay, progress, getRow);
  progress.setAttribute('aria-live', 'polite');
  progress.hidden = stopGet.hidden = true;
  let getting = false;
  const mb = n => Math.round(n / 1048576);
  const showGetting = on => { getting = on; getIt.hidden = notNow.hidden = on; stopGet.hidden = !on; refit(); };
  const say = t => { progress.textContent = t; progress.hidden = !t; refit(); };
  notNow.addEventListener('click', closeTray);
  stopGet.addEventListener('click', () => invoke('stop_get_browser').catch(e => tell(String(e))));
  getIt.addEventListener('click', async () => {
    const on = new Channel();
    on.onmessage = p => {
      if (p?.kind !== 'Progress' || !Number.isFinite(p.done)) return;
      say(Number.isFinite(p.total) ? `Downloaded ${mb(p.done)} of ${mb(p.total)} MB` : `Downloaded ${mb(p.done)} MB`);
    };
    say('');
    showGetting(true);
    try {
      say(String(await invoke('get_browser', { on })));
      getting = false;
      stopGet.hidden = true;
      onGot();
    } catch (e) {
      showGetting(false);
      say(String(e));
    }
  });
  async function getBrowser() {
    const t = await invoke('browser_to_get').catch(() => null);
    if (!t || typeof t.version !== 'string' || typeof t.folder !== 'string') return tell('Could not read which browser to get. Try again.');
    getSay.textContent = `Wilco downloads Chrome for Testing ${t.version} from Google (about 210 MB) into ${t.folder}. It is used only by the crew, on the private desk, and is checked against a fingerprint kept in Wilco. Installing chromium with your package manager keeps it patched for you instead.`;
    if (!getting) { say(''); showGetting(false); }
    openTray('Get a browser for the crew', b => b.append(getBox), 'compass');
  }

  function open() {
    openTray('Browse', t => t.append(box), 'compass');
    readLogins();
    refresh();
  }

  return {
    open, refresh, getBrowser,
    get isOpen() { return box.isConnected; },
    /** Every piece of a Browse job: the tray is read again after each step, failure, card and the end. */
    onPiece(p) { if (AFTER.has(p.kind)) refresh(); },
  };
}
