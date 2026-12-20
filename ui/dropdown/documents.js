// Documents in the panel: files read into the conversation, their tray and chip, and the
// answer's citations. File names, page text and the model's words are untrusted: text only.
import { ic, tip } from './look/icons.js';
import { el } from './now.js';
import { openTray, refit } from './trays.js';

/** What the reader takes: the kinds the file picker offers. */
export const DOC = /\.(txt|md|pdf|docx)$/i;
// "[lease-2026.pdf, page 4]" or "[notes.txt, part 2]", as the documents job asks the model to cite
const CITE = /\[([^[\]\n]+?), (page|part) (\d+)\]/g;
// "14 pages, read"; a document with no pages (text, Word) is cited by part
const readSay = a => `${a.pages} ${a.paged ? 'page' : 'part'}${a.pages === 1 ? '' : 's'}, read`;

/** `tell(text)`: a command refused; `onChange()`: the documents held changed. */
export function setupDocuments({ invoke, Channel, tell, onChange }) {
  const docs = [];           // { name, state: 'reading' | 'read' | 'failed', say, li }
  const list = el('ul', 'docs'), more = el('button', 'drop');
  more.type = 'button';
  more.addEventListener('click', pick);

  function paint(d) {
    d.li.querySelector('b').textContent = d.name;
    d.li.querySelector('.say').textContent = d.say;
    d.li.classList.toggle('now', d.state === 'reading');
    d.li.classList.toggle('fail', d.state === 'failed');
  }
  const label = () => more.replaceChildren(ic('plus'), docs.length ? 'Drop more here or pick files' : 'Drop files here or pick them');
  function changed() {
    label();
    refit();
    onChange();
  }
  function row(d) {
    const tile = el('span', 'tile'), words = el('div', 'n'), x = el('button', 'x');
    tile.append(ic('doc'));
    words.append(el('b'), el('span', 'say'));
    x.type = 'button';
    x.append(ic('x'));
    tip(x, 'Remove', '', 'end');
    x.addEventListener('click', () => remove(d));
    d.li = el('li', 'doc');
    d.li.append(tile, words, x);
    paint(d);
    list.append(d.li);
  }
  function remove(d) {
    const i = docs.indexOf(d);
    if (i < 0) return;
    docs.splice(i, 1);
    d.li.remove();
    // a read under way stops; one that ends anyway is taken back out (see read)
    if (d.state === 'reading') invoke('stop_reading', { path: d.path }).catch(() => {});
    if (d.state === 'read') invoke('remove_attached', { name: d.name }).catch(e => tell(String(e)));
    changed();
  }
  function removeAll() { [...docs].forEach(remove); }

  async function read(path) {
    const d = { name: path.split('/').pop(), path, state: 'reading', say: 'Reading' };
    docs.push(d);
    row(d);
    // a name that is not UTF-8 arrives with its unreadable letters replaced, so that file cannot be found
    if (path.includes('�')) {
      Object.assign(d, { state: 'failed', say: "This file's name has letters that cannot be read. Rename it and add it again." });
      return paint(d);
    }
    const on = new Channel();
    on.onmessage = p => { if (d.state === 'reading' && p.kind === 'Page') { d.say = `Reading, page ${p.page} of ${p.of}`; paint(d); } };
    try {
      const a = await invoke('read_document', { path, on });
      Object.assign(d, { name: a.name, state: 'read', say: readSay(a) });
    } catch (e) {
      Object.assign(d, { state: 'failed', say: String(e) });
    }
    // New was pressed, or its x, while it was read: it does not belong to this conversation
    if (!docs.includes(d)) return d.state === 'read' && invoke('remove_attached', { name: d.name }).catch(() => {});
    paint(d);
    changed();
  }

  function open() {
    label();
    openTray('Documents', box => box.append(list, more));
  }
  function add(paths) {
    open();
    paths.forEach(read);
    changed();
  }
  function pick() {
    invoke('pick_files').then(ps => ps?.length && add(ps), e => tell(String(e)));
  }

  /** One chip per passage the answer cites from a document held, on a line of their own in `acts`. */
  function cite(acts, words) {
    const held = new Set(docs.filter(d => d.state === 'read').map(d => d.name)), seen = new Set(), line = el('span', 'cites');
    for (const [, name, unit, n] of words.matchAll(CITE)) {
      const label = `${name} ${unit === 'page' ? 'p.' : 'part'} ${n}`;
      if (!held.has(name) || seen.has(label)) continue;
      seen.add(label);
      const b = el('button', 'cite');
      b.type = 'button';
      Object.assign(b.dataset, { name, n, label });
      b.append(ic('doc'), el('span', '', label));
      line.append(b);
    }
    if (seen.size) acts.append(line);
  }
  /** A cited passage's page in the tray, with the way to the file itself. */
  function show(b) {
    const { name, n, label } = b.dataset;
    invoke('attached_page', { name, page: Number(n) }).then(text => openTray(label, box => {
      const go = el('button', 'act');
      go.type = 'button';
      go.append(ic('ext'), el('span', '', 'Open the file'));
      go.addEventListener('click', () => invoke('open_attached', { name }).catch(e => tell(String(e))));
      box.append(el('p', 'passage', text), go);
    }, 'doc', b), e => tell(String(e)));
  }

  /** New: the panel lets them go (the backend is told by New itself); reads under way stop. */
  function clear() {
    for (const d of docs) if (d.state === 'reading') invoke('stop_reading', { path: d.path }).catch(() => {});
    docs.length = 0;
    list.replaceChildren();
    changed();
  }
  /** A reopened conversation's documents, already read. */
  function reopened(attached) {
    clear();
    // a web page an older Wilco read does not come back (nor a PDF from the web)
    for (const a of attached.filter(x => x.kind === 'document' && !/^https?:\/\//.test(x.from))) {
      const d = { name: a.name, state: 'read', say: readSay(a) };
      docs.push(d);
      row(d);
    }
    changed();
  }

  return {
    open, add, cite, show, clear, reopened, removeAll,
    /** documents held or being read */
    get count() { return docs.filter(d => d.state !== 'failed').length; },
    get reading() { return docs.some(d => d.state === 'reading'); },
  };
}
