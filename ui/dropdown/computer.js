// Use this computer in the panel: the private desk's tray. Start the desk or stop it, the screen as
// the model last saw it (small, a tap enlarges it), "Looking at the private desk" while it looks, and Stop.
// Open an app: the person (never the model) starts an installed app on the desk.
// The backend's words are untrusted: text only; the picture only as a PNG data URL.
import { ic } from './look/icons.js';
import { el } from './now.js';
import { openTray, refit } from './trays.js';

export const HELP = 'Wilco acts only inside the private desk. It asks before every click and key.';
const PNG = 'data:image/png;base64,';

/** `tell(text)`: a command refused; `onStop()`: stop the job that runs. */
export function setupComputer({ invoke, tell, onStop }) {
  let up = false, starting = false, looking = null;
  const box = el('div', 'pc'), seen = el('img', 'seen'), look = el('p', 'looking', 'Looking at the private desk');
  const desk = el('button', 'act desk'), stop = el('button', 'act stop'), acts = el('div', 'acts');
  const apps = el('button', 'act apps', 'Open an app'), list = el('div', 'applist');
  desk.type = stop.type = apps.type = 'button';
  list.hidden = true;
  stop.append(ic('stop'), el('span', '', 'Stop'));
  seen.alt = 'The private desk as Wilco last saw it';
  seen.hidden = look.hidden = stop.hidden = true;
  acts.append(desk, apps, stop);
  box.append(el('p', 'help', HELP), seen, look, acts, list);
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
    desk.textContent = starting ? 'Starting the private desk' : up ? 'Stop it' : 'Start the private desk';
    desk.disabled = starting;
    apps.hidden = !up;
    if (!up) seen.hidden = list.hidden = true;
    refit();
  }
  // the desk lives in the app, not this page: asked again whenever it may have changed
  async function refresh() {
    const now = await invoke('desk_up').catch(() => null);
    if (typeof now !== 'boolean' || starting) return;
    up = now;
    paint();
  }
  async function showSeen() {
    const s = await invoke('desk_seen').catch(() => null);
    if (!up) return;   // the desk stopped while the picture was on its way
    const ok = typeof s === 'string' && s.startsWith(PNG);
    if (ok) seen.src = s;
    seen.hidden = !ok;
    refit();
  }
  paint();

  return {
    open() { openTray('Private desk', t => t.append(box), 'monitor'); refresh(); },
    refresh,
    get isOpen() { return box.isConnected; },
    /** A job on the desk starts (true) or ends (false): Stop is there only while it runs. */
    running(on) {
      stop.hidden = !on;
      if (!on) { looking = null; look.hidden = true; refresh(); }
      refit();
    },
    /** Every piece of the job: a look is live while it runs; after each step, and at each approval, the picture. */
    piece(p) {
      if (p.kind === 'Step' && p.tool === 'eye') { looking = p.id; look.hidden = false; }
      if ((p.kind === 'StepDone' || p.kind === 'StepFailed') && p.id === looking) { looking = null; look.hidden = true; }
      if (p.kind === 'StepDone' || p.kind === 'Approve') showSeen();
      refit();
    },
  };
}
