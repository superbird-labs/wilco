// Getting more models: find them on Hugging Face, see how each fits this
// computer, download one. Lives on the full app's Add a model. Names from
// the internet go on the page as text.
import { el } from './now.js';
import { crewOf } from './look/crew.js';
import { wing } from './look/wing.js';
import { ic } from './look/icons.js';

const FIT = { Fast: 'Runs on the graphics card', Slower: 'Runs, split with memory', TooBig: 'Too big for this computer' };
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

/* `list` gets the found models; `form` holds the search box; `onAdded` runs once a download is in the engine;
   `aboard(name)` says a model is on disk already; `fitLine(size)` draws how it would sit on the card and in memory */
export function setupMore({ list, form, invoke, Channel, onAdded = () => {}, aboard = () => false, fitLine = () => [] }) {
  const find = form.querySelector('input');
  let found = [], plans = {}, fetching = null;

  function row(f) {
    const li = el('li', 'row');
    li.dataset.repo = f.repo;
    const [who, name] = f.repo.split('/');
    const plan = plans[f.repo];
    const dl = fetching && fetching.repo === f.repo ? fetching : null;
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
      const [bars, words] = fitLine(plan.size);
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
    } else if (aboard(name.replace(/-GGUF$/i, ''))) {
      const st = el('span', 'st');
      st.append(face ? Object.assign(el('img', 'av'), { src: face, alt: '' }) : wing(), 'Aboard');
      acts.append(st);
    } else if (plan?.fit !== 'TooBig') {
      const b = button('Download', () => get(f.repo), 'download');
      b.disabled = !plan || !!plan.error || (fetching && fetching.kind === 'Progress');
      acts.append(b);
    }
    const meta = el('p', 'meta', bits.filter(Boolean).join(', '));
    if (going) {
      // coming aboard: what is done, how fast, and how long is left
      const status = el('p', 'status');
      const rate = dl.rate ? `, ${(dl.rate / 2 ** 20).toFixed(1)} MB a second, about ${left((dl.total - dl.done) / dl.rate)} left` : '';
      status.append(el('span', 'radio', 'Downloading.'), ' ', el('span', 'live', dl.text), rate);
      top.append(meta);
      li.append(pf, top, bar, status, acts);
    } else li.append(pf, top, meta, fit, acts);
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

  function get(repo) {
    const on = new Channel();
    fetching = { repo, kind: 'Progress', done: 0, total: plans[repo]?.size || 0, text: 'Starting' };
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
    invoke('download', { repo, on }).catch(e => on.onmessage({ kind: 'Failed', text: String(e) }));
    draw();
  }

  async function search(query) {
    list.replaceChildren(el('li', 'note', 'Looking on Hugging Face…'));
    try {
      found = await invoke('search', { query }) || [];
    } catch (e) {
      found = [];
      return list.replaceChildren(el('li', 'note', String(e)));
    }
    const hint = form.querySelector('.hint');
    if (hint) hint.textContent = found.length === 1 ? '1 file that suits Wilco' : `${found.length} files that suit Wilco`;
    if (!found.length) return list.replaceChildren(el('li', 'note', 'Nothing found. Try another name.'));
    draw();
    for (const f of found) {
      if (plans[f.repo] && !plans[f.repo].error) continue;
      invoke('plan', { repo: f.repo })
        .then(p => { plans[f.repo] = p; }, e => { plans[f.repo] = { error: String(e) }; })
        .finally(draw);
    }
  }

  form.addEventListener('submit', e => { e.preventDefault(); search(find.value.trim() || null); });
  return { search };
}
