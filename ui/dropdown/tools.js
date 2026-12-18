// The field's "+" and "/" menu: what can be added to a question, and what Wilco can do.
// One list in two groups; each row says who does it and its shortcut. Only working tools are given.
import { ic } from './look/icons.js';
import { el } from './now.js';

/** `items()`: [{ id, group, icon, name, who, key, word, off?, fix? }], looked at each time the menu opens;
 *  an `off` row says why in `who`, and opens nothing; with a `fix` ({ label, act }) it runs that instead.
 *  `onPick(id)` runs the chosen one; `onToggle(open)` is told when it opens or closes. */
export function setupTools({ menu, input, items, onPick, onToggle = () => {} }) {
  let rows = [], at = 0, bySlash = false;
  const open = () => !menu.hidden;
  // "/re" matches a tool's word or the start of any word of its name
  const matches = (t, q) => !q || t.word.startsWith(q) || t.name.toLowerCase().split(' ').some(w => w.startsWith(q));

  function draw(q) {
    rows = items().filter(t => matches(t, q));
    if (!rows.length) return close();
    at = Math.min(at, rows.length - 1);
    let group = null;
    const kids = [];
    rows.forEach((t, i) => {
      if (t.group !== group) kids.push(el('p', 'g', (group = t.group)));
      const b = el('button', 'mi'), tile = el('span', 'tile'), words = el('span', 'n');
      b.type = 'button';
      b.id = `tool-${t.id}`;
      b.setAttribute('role', 'option');
      b.setAttribute('aria-selected', String(i === at));
      if (t.off) b.classList.add('off');
      if (t.off && !t.fix) b.setAttribute('aria-disabled', 'true');
      b.tabIndex = -1;
      tile.append(ic(t.icon));
      words.append(el('b', '', t.name), el('span', '', t.who));
      b.append(tile, words, ...(t.off && t.fix ? [el('span', 'mend', t.fix.label)] : t.key ? [el('kbd', '', t.key)] : []));
      b.addEventListener('mousedown', e => e.preventDefault());   // the words keep the focus
      b.addEventListener('click', () => pick(i));
      kids.push(b);
    });
    menu.replaceChildren(...kids);
    input.setAttribute('aria-activedescendant', `tool-${rows[at].id}`);
    if (!open()) { menu.hidden = false; input.setAttribute('aria-expanded', 'true'); onToggle(true); }
  }
  function close() {
    if (!open()) return false;
    menu.hidden = true;
    bySlash = false;
    input.setAttribute('aria-expanded', 'false');
    input.removeAttribute('aria-activedescendant');
    onToggle(false);
    return true;
  }
  function pick(i) {
    const t = rows[i];
    if (bySlash) input.value = '';
    close();
    if (t && !t.off) onPick(t.id);
    else t?.fix?.act();
  }
  // typing "/" at the start opens it, and what follows filters it; other words close it
  input.addEventListener('input', () => {
    const v = input.value;
    if (/^\/\S*$/.test(v)) { bySlash = true; at = 0; return draw(v.slice(1).toLowerCase()); }
    close();
  });

  return {
    open() { bySlash = false; at = 0; draw(''); },
    close,
    get isOpen() { return open(); },
    /** Arrow keys, Enter and Esc while it is open; true when the key was its own. */
    key(e) {
      if (!open()) return false;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        at = (at + (e.key === 'ArrowDown' ? 1 : rows.length - 1)) % rows.length;
        draw(bySlash ? input.value.slice(1).toLowerCase() : '');
      } else if (e.key === 'Enter' && !e.shiftKey) pick(at);
      else if (e.key === 'Escape') close();
      else return false;
      e.preventDefault();
      return true;
    },
  };
}
