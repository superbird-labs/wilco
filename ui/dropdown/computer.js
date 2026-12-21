// Use this computer in the panel: its tray. Private desk (the default) or Your screen, the person's
// own. Start the desk or stop it, the screen as the model last saw it (small, a tap enlarges it),
// "Looking at ..." while it looks, and Stop (Super+Esc on Your screen, Cmd+Esc on a Mac).
// Where there is no private desk (a Mac) the tray is Your screen only, and it first says why
// macOS will ask for Screen Recording and Accessibility.
// Open an app: the person (never the model) starts an installed app on the desk.
// The backend's words are untrusted: text only; the picture only as a PNG data URL.
import { ic } from './look/icons.js';
import { el } from './now.js';
import { openTray, refit } from './trays.js';

export const HELP = 'Wilco acts only inside the private desk. It asks before every click and key.';
export const SCREEN_HELP = 'Wilco acts on your own screen and asks before every action, whatever the approval setting. After Do it it brings the window to the front first, so a menu that was open closes. Super+Esc stops it.';
const PNG = 'data:image/png;base64,';

/** `tell(text)`: a command refused; `onStop()`: stop the job that runs; `onChange()`: the choice changed;
 *  `onAsk()`: a card asks on Your screen and the tray has folded: bring the card into view. */
export function setupComputer({ invoke, tell, onStop, onChange = () => {}, onAsk = () => {} }) {
  let up = false, starting = false, looking = null, yours = false, running = false;
  // from can(): no private desk here, so Your screen only; the keys that stop a job
  let screenOnly = false, stopKeys = 'Super+Esc', asked = false;
  const box = el('div', 'pc'), seen = el('img', 'seen'), look = el('p', 'looking'), help = el('p', 'help');
  const desk = el('button', 'act desk'), stop = el('button', 'act stop'), acts = el('div', 'acts');
  const apps = el('button', 'act apps', 'Open an app'), list = el('div', 'applist'), mode = el('div', 'mode');
  const superEsc = el('kbd', '', 'Super+Esc');
  const perm = el('div', 'perm'), permLine = el('p'), permBtn = el('button', 'act');
  permBtn.type = 'button';
  perm.append(permLine, permBtn);
  perm.hidden = true;
  // after the why, Continue lets macOS ask; once asked, Try again reads it again
  permBtn.addEventListener('click', () => { asked = true; access(true); });
  desk.type = stop.type = apps.type = 'button';
  list.hidden = true;
  stop.append(ic('stop', 'act-stop'), el('span', '', 'Stop'), superEsc);
  seen.hidden = look.hidden = stop.hidden = true;
  // Private desk or Your screen: the person picks, never the model
  const modes = [[false, 'Private desk'], [true, 'Your screen']].map(([mine, label]) => {
    const b = el('button', 'act', label);
    b.type = 'button';
    b.addEventListener('click', () => choose(mine));
    mode.append(b);
    return [mine, b];
  });
  mode.setAttribute('role', 'group');
  mode.setAttribute('aria-label', 'Where Wilco works');
  acts.append(desk, apps, stop);
  box.append(mode, help, perm, seen, look, acts, list);
  /** Whether Wilco may see and act on this screen; the step that says what to do when not. */
  async function access(ask) {
    if (!screenOnly) return;
    const why = await invoke('screen_access', { ask }).then(() => null, e => String(e));
    perm.hidden = why === null;
    if (why !== null) {
      permLine.textContent = why;
      permBtn.textContent = asked ? 'Try again' : 'Continue';
    }
    refit();
  }
  async function choose(mine) {
    if (mine === yours || running) return;
    yours = mine;
    seen.hidden = true;
    paint();
    onChange();
    const got = await invoke('screen_choice', { yours: mine }).catch(e => { tell(String(e)); return null; });
    if (typeof got === 'boolean' && got !== yours) { yours = got; paint(); onChange(); }
  }
  apps.addEventListener('click', async () => {
    if (!list.hidden) { list.hidden = true; return refit(); }
    const got = await invoke('desk_apps').catch(e => { tell(String(e)); return null; });
    if (!Array.isArray(got) || !up) return;
    list.replaceChildren(...got.filter(a => typeof a?.id === 'string' && typeof a?.name === 'string').map(a => {
      const b = el('button', 'app', a.name);
      b.type = 'button';
      b.addEventListener('click', () => {
        list.hidden = true;
        refit();
        invoke('open_app', { id: a.id }).catch(e => tell(String(e)));
      });
      return b;
    }));
    if (!got.length) list.append(el('p', 'none', 'No apps were found.'));
    list.hidden = false;
    refit();
  });
  seen.addEventListener('click', () => seen.classList.toggle('big'));
  stop.addEventListener('click', () => { onStop(); refresh(); });
  desk.addEventListener('click', async () => {
    if (starting) return;
    if (up) {
      up = false;
      paint();
      return invoke('stop_desk').catch(e => tell(String(e)));
    }
    starting = true;
    paint();
    try { await invoke('start_desk'); up = true; } catch (e) { tell(String(e)); }
    starting = false;
    paint();
  });
  function paint() {
    const where = yours ? 'Your screen' : 'Private desk';
    for (const [mine, b] of modes) b.setAttribute('aria-pressed', String(mine === yours));
    mode.hidden = running || screenOnly;
    const name = box.parentElement?.querySelector('.th .name');
    if (name) name.textContent = where;
    help.textContent = yours ? SCREEN_HELP.replace('Super+Esc', stopKeys) : HELP;
    look.textContent = yours ? 'Looking at your screen' : 'Looking at the private desk';
    seen.alt = `${yours ? 'Your screen' : 'The private desk'} as Wilco last saw it`;
    superEsc.hidden = !yours;
    superEsc.textContent = stopKeys;
    desk.textContent = starting ? 'Starting the private desk' : up ? 'Stop it' : 'Start the private desk';
    desk.disabled = starting;
    desk.hidden = yours;
    apps.hidden = yours || !up;
    if (yours) list.hidden = true;
    // the private desk's picture goes with it; Your screen's last one stays, in memory only
    else if (!up) seen.hidden = list.hidden = true;
    refit();
  }
  // the desk and the choice live in the app, not this page: asked again whenever they may have changed
  async function refresh() {
    if (screenOnly) { paint(); onChange(); return access(false); }
    const [now, mine] = await Promise.all([invoke('desk_up').catch(() => null), invoke('screen_choice', {}).catch(() => null)]);
    if (starting) return;
    if (typeof now === 'boolean') up = now;
    if (typeof mine === 'boolean' && !running) yours = mine;
    paint();
    onChange();
  }
  async function showSeen() {
    const s = await invoke('desk_seen').catch(() => null);
    if (!up && !yours) return;   // the desk stopped while the picture was on its way
    const ok = typeof s === 'string' && s.startsWith(PNG);
    if (ok) seen.src = s;
    seen.hidden = !ok;
    refit();
  }
  paint();

  return {
    open() { openTray(yours ? 'Your screen' : 'Private desk', t => t.append(box), 'monitor'); refresh(); },
    refresh,
    /** What this computer can do (the platform's table): Your screen only where it has no
     *  private desk, and its stop keys. No answer: as on Linux. */
    can(c) {
      screenOnly = !!c?.private_desk && !c?.your_screen;
      if (typeof c?.stop_keys === 'string') stopKeys = c.stop_keys;
      if (screenOnly) yours = true;
      paint();
    },
    get isOpen() { return box.isConnected; },
    /** Where a job works: the person's own screen (true) or the private desk. */
    get yours() { return yours; },
    /** A job on the desk starts (true) or ends (false): Stop is there only while it runs. */
    running(on) {
      running = on;
      stop.hidden = !on;
      box.hidden = false;
      if (!on) { looking = null; look.hidden = true; refresh(); }
      paint();
    },
    /** Every piece of the job: a look is live while it runs; after each step, and at each approval, the picture. */
    piece(p) {
      if (p.kind === 'Step' && p.tool === 'eye') { looking = p.id; look.hidden = false; }
      if ((p.kind === 'StepDone' || p.kind === 'StepFailed') && p.id === looking) { looking = null; look.hidden = true; }
      if (p.kind === 'StepDone' || p.kind === 'Approve') showSeen();
      // on Your screen the card carries the crop: the tray folds to its header so the whole card shows
      if (yours && p.kind === 'Approve') box.hidden = true;
      if (['Answered', 'StepDone', 'StepFailed'].includes(p.kind)) box.hidden = false;
      refit();
      if (yours && p.kind === 'Approve') onAsk();
    },
  };
}
