// Read a web page in the panel: the consent tray, one page at a time, each only after "Get this page".
// Page titles, addresses and the backend's words are untrusted: text only.
import { ic, tip } from './look/icons.js';
import { el } from './now.js';
import { openTray, closeTray, refit } from './trays.js';
import { CONSENT } from './trail.js';

/** A page, or a PDF, that came from the web (a reopened session holds them as attached). */
export const fromWeb = a => a.kind === 'page' || /^https?:\/\//.test(a.from);
const site = url => { try { return new URL(url).hostname; } catch { return ''; } };
const bare = url => url.replace(/^https?:\/\//, '').replace(/\/$/, '');
const readSay = a => `${(a.words || 0).toLocaleString('en')} words, read`;

/** `tell(text)`: a command refused; `onChange()`: the pages held changed. */
export function setupWebpage({ invoke, tell, onChange }) {
  const pages = [];          // { name, url, words, state: 'getting' | 'read' | 'failed', say, li }
  const fresh = [];          // pages got since the last question: their tiles go with the next one
  const list = el('ul', 'docs'), ask = el('div', 'ask-web'), address = el('input', 'address');
  const moved = el('p', 'moved'), get = el('button', 'act'), cancel = el('button', 'act');
  address.type = 'url';
  address.placeholder = 'https://';
  address.spellcheck = false;
  address.setAttribute('aria-label', 'Web address');
  moved.hidden = true;
  get.type = cancel.type = 'button';
  get.append(ic('globe'), el('span', '', 'Get this page'));
  cancel.append(ic('x'), el('span', '', 'Cancel'));
  const acts = el('div', 'acts');
  acts.append(get, cancel);
  ask.append(moved, address, el('p', 'consent', CONSENT), acts);
  // Enter only goes to the button: the page is got by pressing it, never by the address alone
  address.addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); get.focus(); } });
  address.addEventListener('input', () => { moved.hidden = true; });
  get.addEventListener('click', () => fetchPage(address.value.trim()));
  cancel.addEventListener('click', () => { reset(); closeTray(); });

  function reset() { address.value = ''; moved.hidden = true; }
  function paint(p) {
    p.li.querySelector('b').textContent = p.name;
    p.li.querySelector('.site').textContent = site(p.url);
    p.li.querySelector('.say').textContent = p.say;
    p.li.classList.toggle('now', p.state === 'getting');
    p.li.classList.toggle('fail', p.state === 'failed');
  }
  function changed() { refit(); onChange(); }
  function row(p) {
    const tile = el('span', 'tile'), words = el('div', 'n'), x = el('button', 'x');
    tile.append(ic('globe'));
    words.append(el('b'), el('span', 'site'), el('span', 'say'));
    x.type = 'button';
    x.append(ic('x'));
    tip(x, 'Remove', '', 'end');
    x.addEventListener('click', () => remove(p));
    p.li = el('li', 'doc page');
    p.li.title = p.url;
    p.li.append(tile, words, x);
    paint(p);
    list.append(p.li);
  }
  function remove(p) {
    const i = pages.indexOf(p);
    if (i < 0) return;
    pages.splice(i, 1);
    if (fresh.includes(p)) fresh.splice(fresh.indexOf(p), 1);
    p.li.remove();
    if (p.state === 'getting') invoke('stop_reading', { path: p.url }).catch(() => {});
    if (p.state === 'read') invoke('remove_attached', { name: p.name }).catch(e => tell(String(e)));
    changed();
  }

  async function fetchPage(url) {
    if (!url) return address.focus();
    reset();
    const p = { name: bare(url), url, state: 'getting', say: 'Getting the page' };
    pages.push(p);
    row(p);
    changed();
    try {
      const a = await invoke('fetch_page', { url });
      Object.assign(p, { name: a.name, url: a.from, words: a.words, state: 'read', say: readSay(a) });
    } catch (e) {
      // it moved to another site: that site is asked about on its own, with its full address
      if (e?.asks) {
        // New, or its x, while it was asked: it does not belong to this conversation
        if (!pages.includes(p)) return;
        p.li.remove();
        pages.splice(pages.indexOf(p), 1);
        address.value = e.asks;
        moved.textContent = e.text;
        moved.hidden = false;
        // the tray was closed meanwhile: said where it went, and the tray keeps it for when it opens
        if (!ask.isConnected) tell(`${e.text.replace(/\.$/, '')}: ${e.asks}. Open Read a web page to get it from there.`);
        return changed();
      }
      Object.assign(p, { state: 'failed', say: e?.text ?? String(e) });
    }
    // New was pressed, or its x, while it was got: it does not belong to this conversation
    if (!pages.includes(p)) return p.state === 'read' && invoke('remove_attached', { name: p.name }).catch(() => {});
    if (p.state === 'read') fresh.push(p);
    paint(p);
    changed();
  }

  function open() {
    openTray('Read a web page', box => box.append(list, ask), 'globe');
    address.focus();
  }
  function clear() {
    for (const p of pages) if (p.state === 'getting') invoke('stop_reading', { path: p.url }).catch(() => {});
    pages.length = fresh.length = 0;
    list.replaceChildren();
    reset();
    changed();
  }
  /** A reopened conversation's pages, already got: their saved text answers, nothing is fetched. */
  function reopened(attached) {
    clear();
    for (const a of attached.filter(fromWeb)) {
      const p = { name: a.name, url: a.from, words: a.words, state: 'read', say: readSay(a) };
      pages.push(p);
      row(p);
    }
    changed();
  }
  /** The pages got since the last question, as done tiles at the head of `trail`. */
  function tiles(trail) {
    for (const p of fresh.splice(0)) {
      const text = `Got ${bare(p.url)}, ${(p.words || 0).toLocaleString('en')} words`;
      trail.step('globe', { key: `got-${p.url}`, text, doneText: text, title: p.url });
      trail.close(`got-${p.url}`);
    }
  }

  return {
    open, clear, reopened, tiles,
    removeAll() { [...pages].forEach(remove); },
    /** pages held or being got */
    get count() { return pages.filter(p => p.state !== 'failed').length; },
    get getting() { return pages.some(p => p.state === 'getting'); },
  };
}
