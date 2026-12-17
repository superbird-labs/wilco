// The models view: a board of the jobs and the model doing each, with what
// fills the memory right now on top. Getting more lives in the full app.
// Everything from the app or the internet goes on the page as text.
import { ic, tip } from './look/icons.js';
import { setupBoard } from './roles.js';
import { drawRunning, drawMemory } from './now.js';
import { afterRestart } from './more.js';

const gb = b => `${(b / 2 ** 30).toFixed(1)} GB`;
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};
// an icon button, its words a label on hover and focus
const button = (icon, label, on) => {
  const b = el('button', 'ib');
  b.type = 'button';
  b.append(ic(icon));
  tip(b, label, '', 'end');
  b.addEventListener('click', on);
  return b;
};

export function setupModels({ invoke, Channel, busy, foot, onChange = () => {}, onFetch = () => {} }) {
  const $ = s => document.querySelector(s);
  const card = $('.card'), running = $('.now-strip .running'), memory = $('.now-strip .mem-strip');
  let mine = [], now = null;

  const tell = e => foot('Not done', String(e));
  const board = setupBoard({
    list: $('#board'), invoke, Channel, tell, icons: true,
    onSaid: ev => {
      busy('sample', ev.kind === 'Speaking' || ev.kind === 'Waiting');
      if (ev.kind === 'Waiting') foot('Getting the voice ready', ev.text);
      else if (ev.kind === 'Speaking') foot('Speaking', 'A short sample of the voice');
      else if (ev.kind === 'Done') foot('Ready', '');
      else foot('Not said', ev.text);
    },
  });
  const ctx = { invoke, Channel, tell, icons: true };
  const drawStrip = () => { drawRunning(running, now, ctx); drawMemory(memory, now); };
  drawStrip();

  /* a model's state from the engine's own stream: the footer, and the board until the next picture */
  function change({ id, state }) {
    onChange(id, state);
    const m = mine.find(x => x.id === id);
    if (!m) return;
    m.state = state;
    busy('load', mine.some(x => x.state.kind === 'Loading'));
    if (state.kind === 'Loading') foot('Loading', `${id}, ${Math.round((state.progress || 0) * 100)}%`);
    // once loaded or unloaded the footer says Ready with what is in memory, kept up to date by the app
    else if (state.kind === 'Loaded') foot('Ready', `${id} is loaded`);
    else foot('Ready', `${id} is unloaded`);
    board.models(mine);
  }

  /* the end-to-end check's download (WILCO_SELFTEST=get:<repo>): Now shows it, with its Stop */
  function getModel(repo) {
    const on = new Channel();
    const name = repo.split('/')[1];
    busy('fetch', true);
    on.onmessage = async ev => {
      onFetch(repo, ev);
      if (ev.kind === 'Progress') return foot('Downloading', `${name}, ${gb(ev.done).replace(' GB', '')} of ${gb(ev.total)}`);
      busy('fetch', false);
      if (ev.kind !== 'Done') return foot('Not downloaded', ev.text);
      foot('Downloaded', `${name}. Adding it to the engine`);
      await afterRestart(invoke);
      await refresh();
    };
    invoke('download', { repo, on }).catch(e => on.onmessage({ kind: 'Failed', text: String(e) }));
  }

  async function refresh() {
    const roles = board.refresh();
    try { mine = await invoke('models') || []; } catch (e) { tell(e); }
    busy('load', mine.some(x => x.state.kind === 'Loading'));
    board.models(mine);
    const on = new Channel();
    on.onmessage = change;
    invoke('watch_models', { on });
    return roles;
  }

  const api = {
    show() {
      card.dataset.view = 'models';
      // the first job takes the keys once the board is there
      refresh().then(() => { if (card.dataset.view === 'models' && !$('.shelf').contains(document.activeElement)) board.focus(); });
    },
    hide() { card.dataset.view = 'ask'; },
    /* one step back: an open chooser closes, then Models goes back to the box; false at the box */
    back() {
      if (card.dataset.view !== 'models') return false;
      if (board.close()) return true;
      api.hide();
      api.onBack?.();
      return true;
    },
    refresh() { if (card.dataset.view === 'models') refresh(); },
    /* the app's live picture of what is running */
    now(n) { now = n; drawStrip(); board.now(n); },
    get(repo) { card.dataset.view = 'models'; refresh(); getModel(repo); },
  };
  $('#back').addEventListener('click', () => api.back());
  $('#shelf-full').addEventListener('click', () => invoke('open_sheets', { view: 'computer' }).catch(tell));
  return api;
}

/* first run: no model to talk to yet. What this computer can do, models found
   elsewhere to use as they are, and the starter pack or just a quick model. */
const FAST = 12.5e6;  // bytes a second on a 100 Mbit line, for the time shown before a download
const minutes = s => (s < 90 ? 'about a minute' : `about ${Math.round(s / 60)} minutes`);

export function setupFirstRun({ invoke, Channel, busy, foot, onShow = () => {} }) {
  const $ = s => document.querySelector(s);
  const card = $('.card'), sheet = $('.first'), can = $('.first .can'), found = $('.first .found');
  const choices = $('.first .choices'), doing = $('.first .doing'), bar = $('.first .bar'), stop = $('.first .halt');
  const licences = $('.first .licences');
  let data = null, getting = null, starting = false;

  function cost(btn, pack) {
    const left = pack.left < pack.size ? `${gb(pack.left)} left` : gb(pack.size);
    btn.querySelector('.cost').textContent = `${left}, ${minutes(pack.left / FAST)}`;
  }

  function draw() {
    can.textContent = data.can;
    found.replaceChildren(...data.found.map(f => {
      const li = el('li', 'row');
      const top = el('div', 'top');
      top.append(el('span', 'name', f.label), button('check', 'Use these', () => useFolder(f.path)));
      li.append(top, el('p', 'meta', `Ready to use, no download: ${f.models.join(', ')}`));
      return li;
    }));
    found.hidden = !data.found.length;
    cost($('#starter'), data.starter);
    cost($('#talk-only'), data.talk);
    // one line per licence, naming the models under it
    const by = new Map();
    for (const m of data.starter.models) by.set(m.licence, [...(by.get(m.licence) || []), m.name]);
    licences.replaceChildren(...[...by].map(([l, names]) => el('li', null, `${names.join(', ')}: ${l}`)));
    sheet.dataset.getting = getting ? 'yes' : '';
  }

  function useFolder(path) {
    invoke('use_folder', { path }).then(() => {
      doing.textContent = 'Starting the models found there…';
      starting = true;
      busy('first', true);
    }, e => { doing.textContent = String(e); });
  }

  function get(which) {
    const on = new Channel();
    const t0 = Date.now();
    getting = { which };
    busy('first', true);
    doing.textContent = 'Starting the download';
    bar.style.setProperty('--done', '0');
    on.onmessage = ev => {
      if (ev.kind === 'Progress') {
        const secs = (Date.now() - t0) / 1000, rate = ev.done / Math.max(secs, 0.001);
        const eta = secs > 3 && rate > 0 ? `, ${minutes((ev.total - ev.done) / rate)} left` : '';
        doing.textContent = `${gb(ev.done).replace(' GB', '')} of ${gb(ev.total)}${eta}`;
        bar.style.setProperty('--done', String(ev.done / ev.total));
        return foot('Downloading', `${which === 'starter' ? 'The starter pack' : 'A quick model'}, ${doing.textContent}`);
      }
      getting = null;
      if (ev.kind === 'Done') {
        doing.textContent = 'Downloaded and checked. Starting the models…';
        starting = true;
        return foot('Downloaded', 'Starting the models');
      }
      busy('first', false);
      doing.textContent = ev.text === 'Stopped.' ? 'Stopped. It carries on from where it stopped.' : ev.text;
      foot('No models yet', ev.text === 'Stopped.' ? 'Stopped' : 'Not downloaded');
      api.check(true);
    };
    invoke('get_pack', { which, on }).catch(e => on.onmessage({ kind: 'Failed', text: String(e) }));
    draw();
  }

  $('#starter').prepend(ic('download'));
  $('#talk-only').prepend(ic('msg'));
  stop.append(ic('stop'));
  tip(stop, 'Stop', '', 'end');
  $('#starter').addEventListener('click', () => get('starter'));
  $('#talk-only').addEventListener('click', () => get('talk'));
  stop.addEventListener('click', () => invoke('stop_download'));

  const api = {
    get active() { return card.dataset.view === 'first'; },
    /* asks the app whether this is a first run; shows the sheet if so. `again` refreshes the sizes. */
    async check(again = false) {
      if (data && !again) return true;
      const d = await invoke('first_run').catch(() => null);
      if (!d) return false;
      const fresh = !data;
      data = d;
      card.dataset.view = 'first';
      draw();
      if (fresh) {
        foot('No models yet', 'Get some, or use ones already here');
        $('#starter').focus();
        onShow(d);
      }
      return true;
    },
    /* the engine could not start the models just fetched or chosen: say why, and offer the choices again */
    failed(text) {
      if (!starting) return;
      starting = false;
      busy('first', false);
      doing.textContent = `Could not start the models: ${text}`;
      foot('Could not start', text);
      draw();
    },
    /* the engine is up: the box takes the sheet's place */
    done() {
      if (!api.active) return;
      data = null;
      starting = false;
      busy('first', false);
      card.dataset.view = 'ask';
    },
  };
  return api;
}
