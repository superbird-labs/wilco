// Getting more models: find them on Hugging Face, see how each fits this
// computer, download one. Lives on the full app's Add a model. Names from
// the internet go on the page as text.
import { el } from './now.js';
import { crewOf } from './look/crew.js';
import { wing } from './look/wing.js';
import { ic } from './look/icons.js';

export const FIT = { Fast: 'Runs on the graphics card', Slower: 'Runs, split with memory', TooBig: 'Too big for this computer' };
const gb = b => `${(b / 2 ** 30).toFixed(1)} GB`;
const button = (label, on, icon) => {
  const b = el('button', 'b-btn b-secondary', label);
  b.type = 'button';
  if (icon) b.prepend(ic(icon));
  b.addEventListener('click', on);
  return b;
};

/* the engine restarts to add a download: wait for it to come back; the engine's state, or null */
export async function afterRestart(invoke) {
  let saw = false;
  for (let i = 0; i < 1200; i++) {
    await new Promise(r => setTimeout(r, 250));
    const s = await invoke('status').catch(() => null);
    if (s?.kind === 'Starting') { saw = true; continue; }
    // a restart quicker than our first look still counts after a few seconds
    if (!saw && i < 20) continue;
    return s;
  }
  return null;
}

/* how long is left, as people say it: "about 1 min 45 s" */
const left = s => (s < 60 ? `${Math.ceil(s)} s` : `${Math.floor(s / 60)} min ${Math.round(s % 60)} s`);

const WAIT = 'A download is running. Wait for it, or stop it.';
const NO_SUM = 'The host publishes no checksum for this file, so Wilco cannot check it arrived whole.';
const SOURCES = { hf: 'Hugging Face', modelscope: 'ModelScope' };

/* `list` gets the found models; `form` holds the search box; `onAdded` runs once a download is in the engine;
   `aboard(name)` says a model is on disk already; `fitLine(size)` draws how it would sit on the card and in memory */
export function setupMore({ list, form, invoke, Channel, onAdded = () => {}, aboard = () => false, fitLine = () => [] }) {
  const find = form.querySelector('input');
  const page = form.closest('.add-page') ?? form;
  const linkForm = page.querySelector('form.link'), computer = page.querySelector('#from-computer');
  let found = [], plans = {}, fetching = null, from = 'hf';

  /* a found model, a link or a file from this computer: where it lives, its name, and how it would fit */
  const keyOf = f => (f.kind ? f.repo : `${from}:${f.repo}`);
  const planOf = f => (f.kind === 'link' ? { quant: '', size: f.link.size, fit: f.link.fit } : f.kind === 'file' ? { quant: '', size: f.local.size, fit: f.local.fit } : plans[keyOf(f)]);
  const hostOf = u => { try { return new URL(u).host; } catch { return ''; } };

  function row(f) {
    const li = el('li', 'row');
    li.dataset.repo = f.repo;
    const [who, name] = f.kind === 'link' ? [hostOf(f.link.url), f.link.name.replace(/\.gguf$/i, '')]
      : f.kind === 'file' ? ['this computer', f.local.name.replace(/\.gguf$/i, '')] : f.repo.split('/');
    const plan = planOf(f);
    const dl = fetching && fetching.repo === keyOf(f) ? fetching : null;
    li.dataset.state = dl ? dl.kind : '';
    const going = dl?.kind === 'Progress';
    if (going) li.classList.add('dl', 'card');
    const top = el('div', 'top');
    top.append(el('span', 'name', name.replace(/-GGUF$/i, '')));
    if (!going) top.append(el('span', 'live', dl ? dl.text : ''));
    const bits = [];
    if (plan && !plan.error) bits.push(plan.quant, gb(plan.size));
    bits.push(`from ${who}`);
    if (f.vision) bits.push('reads pictures');
    const fit = el('div', 'fit');
    fit.append(el('b', '', plan ? plan.error || FIT[plan.fit] : ''));
    if (plan && !plan.error) {
      const ln = el('div', 'ln');
      const [bars, words] = fitLine(plan.size, plan.fit);
      if (bars) ln.append(bars, el('small', '', words));
      fit.append(ln);
    }
    // its crew face when it has one, the wing when not
    const pf = el('span', 'pf');
    const face = crewOf(name).face;
    if (face) pf.style.setProperty('--pic', `url("${face}")`);
    else pf.append(wing());
    const bar = el('div', 'bar');
    if (dl && dl.total) bar.style.setProperty('--done', String(dl.done / dl.total));
    const acts = el('div', 'acts');
    if (going) {
      acts.append(button('Stop', () => invoke('stop_download'), 'stop'));
    } else if (f.kind === 'file' && plan.fit !== 'TooBig') {
      // a copy leaves the original where it is; "Use where it is" links to it
      const busy = fetching && fetching.kind === 'Progress';
      for (const [label, symlink] of [['Copy into models', false], ['Use where it is', true]]) {
        const b = button(label, () => get(f, { symlink }));
        b.disabled = !!busy;
        acts.append(b);
      }
      if (busy) acts.append(el('p', 'why', WAIT));
    } else if (aboard(name.replace(/-GGUF$/i, ''))) {
      const st = el('span', 'st');
      st.append(face ? Object.assign(el('img', 'av'), { src: face, alt: '' }) : wing(), 'Aboard');
      acts.append(st);
    } else if (plan?.fit !== 'TooBig' && !plan?.error) {
      const b = button('Download', () => get(f), 'download');
      const busy = fetching && fetching.kind === 'Progress';
      b.disabled = !plan || !!busy;
      acts.append(b);
      // a button that cannot be pressed says why, in one line
      if (!plan) acts.append(el('p', 'why', 'Checking how it fits…'));
      else if (busy) acts.append(el('p', 'why', WAIT));
    }
    const meta = el('p', 'meta', bits.filter(Boolean).join(', '));
    // a link with no published checksum is said so before the yes
    const warn = f.kind === 'link' && !f.link.sha256 ? el('p', 'warn', NO_SUM) : null;
    if (going) {
      // coming aboard: what is done, how fast, and how long is left
      const status = el('p', 'status');
      const rate = dl.rate ? `, ${(dl.rate / 2 ** 20).toFixed(1)} MB a second, about ${left((dl.total - dl.done) / dl.rate)} left` : '';
      status.append(el('span', 'radio', 'Downloading.'), ' ', el('span', 'live', dl.text), rate);
      top.append(meta);
      li.append(pf, top, bar, status, acts);
    } else li.append(pf, top, meta, ...(warn ? [warn] : []), fit, acts);
    return li;
  }

  const head = () => {
    const h = el('li', 'head');
    h.append(el('span', '', 'Model'), el('span', '', 'How it would fit'), el('span'));
    return h;
  };
  // the one coming aboard is lifted out of the list into its own card above it
  const draw = () => {
    if (!found.length) return;
    const rows = found.map(row), dl = rows.filter(r => r.classList.contains('dl'));
    list.replaceChildren(...dl, head(), ...rows.filter(r => !dl.includes(r)));
  };

  function get(f, opts = {}) {
    const on = new Channel(), repo = keyOf(f);
    fetching = { repo, kind: 'Progress', done: 0, total: planOf(f)?.size || 0, text: 'Starting' };
    on.onmessage = async ev => {
      if (ev.kind === 'Progress') {
        // the speed, smoothed over the pieces so far
        const t = performance.now(), was = fetching;
        const r = was?.t && t > was.t ? ((ev.done - was.done) * 1000) / (t - was.t) : 0;
        const rate = was?.rate && r ? was.rate * 0.8 + r * 0.2 : r || was?.rate || 0;
        fetching = { repo, kind: 'Progress', done: ev.done, total: ev.total, t, rate, text: `${gb(ev.done).replace(' GB', '')} of ${gb(ev.total)}` };
      } else if (ev.kind === 'Done') {
        fetching = { repo, kind: 'Done', text: 'Downloaded. Adding it…' };
        draw();
        const s = await afterRestart(invoke);
        if (fetching?.repo === repo) fetching = { repo, kind: s?.kind === 'Failed' ? 'Failed' : 'Done', text: s?.kind === 'Failed' ? s.text : 'Added to the crew.' };
        onAdded();
      } else {
        fetching = { repo, kind: 'Failed', text: ev.text };
      }
      draw();
    };
    // the size sent is the one the person saw: the app checks it again before fetching
    const call = f.kind === 'link' ? invoke('download_link', { url: f.typed, size: f.link.size, on })
      : f.kind === 'file' ? invoke('add_file', { path: f.local.path, symlink: opts.symlink, on })
      : invoke('download', { repo: f.repo, from, on });
    call.catch(e => on.onmessage({ kind: 'Failed', text: String(e) }));
    draw();
  }

  async function search(query) {
    list.replaceChildren(el('li', 'note', `Looking on ${SOURCES[from]}…`));
    const asked = from;
    try {
      const reply = await invoke('search', { query, from });
      if (asked !== from) return;
      found = reply || [];
    } catch (e) {
      if (asked !== from) return;
      found = [];
      return list.replaceChildren(el('li', 'note', String(e)));
    }
    const hint = form.querySelector('.hint');
    if (hint) hint.textContent = found.length === 1 ? '1 file that suits Wilco' : `${found.length} files that suit Wilco`;
    if (!found.length) return list.replaceChildren(el('li', 'note', 'Nothing found. Try another name.'));
    draw();
    for (const f of found) {
      const k = keyOf(f);
      if (plans[k] && !plans[k].error) continue;
      invoke('plan', { repo: f.repo, from })
        .then(p => { plans[k] = p; }, e => { plans[k] = { error: String(e) }; })
        .finally(() => { if (asked === from) draw(); });
    }
  }

  form.addEventListener('submit', e => { e.preventDefault(); search(find.value.trim() || null); });

  // where to look: Hugging Face or ModelScope
  const label = form.querySelector('.hidden');
  for (const b of page.querySelectorAll('.from button')) b.addEventListener('click', () => {
    if (b.dataset.from === from) return;
    from = b.dataset.from;
    for (const x of page.querySelectorAll('.from button')) x.setAttribute('aria-pressed', String(x === b));
    find.placeholder = `Find a model on ${SOURCES[from]}`;
    if (label) label.textContent = find.placeholder;
    list.setAttribute('aria-label', `Found on ${SOURCES[from]}`);
    const hint = form.querySelector('.hint');
    if (hint) hint.textContent = '';
    search(find.value.trim() || null);
  });

  // a link: its size, fit and checksum are shown before anything is fetched
  const show = f => {
    found = [f];
    const hint = form.querySelector('.hint');
    if (hint) hint.textContent = '';
    draw();
  };
  linkForm?.addEventListener('submit', async e => {
    e.preventDefault();
    const url = linkForm.querySelector('#link').value.trim();
    const go = linkForm.querySelector('button[type="submit"]');
    if (!url) return;
    go.disabled = true;
    list.replaceChildren(el('li', 'note', 'Looking at the link…'));
    try {
      const link = await invoke('probe_link', { url });
      // the typed link is what is sent back: its final address may carry no file name
      show({ kind: 'link', repo: `link:${link.name}`, typed: url, link });
    } catch (err) {
      found = [];
      list.replaceChildren(el('li', 'note', String(err)));
    } finally {
      go.disabled = false;
    }
  });
  computer?.addEventListener('click', async () => {
    computer.disabled = true;
    try {
      const local = await invoke('pick_model_file');
      if (local) show({ kind: 'file', repo: `file:${local.name}`, local });
    } catch (err) {
      found = [];
      list.replaceChildren(el('li', 'note', String(err)));
    } finally {
      computer.disabled = false;
    }
  });
  return { search };
}
