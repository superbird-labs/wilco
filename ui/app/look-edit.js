// Make it yours: a model's own name, face from the set, and character line. Everything the
// person types, and every subject name, goes into the page as text only.
import { el, short } from '../now.js';
import { SET, CATEGORIES } from '../look/set.js';
import { setFace, baseOf, crewOf, setLooks } from '../look/crew.js';

const faceIdOf = url => /art\/set\/([^/]+)-portrait\.webp/.exec(url || '')?.[1] ?? null;

export function setupLookEdit({ root, invoke, onSaved }) {
  const $ = s => root.querySelector(s);
  const sheet = $('.look-edit'), name = $('#look-name'), line = $('#look-line');
  const cats = $('.look-edit .cats'), faces = $('.look-edit .faces'), said = $('.look-edit .said');
  const scrim = $('.look-scrim'), save = $('.look-edit .save'), back = $('.look-edit .back');
  let id = null, base = null, face = null, cat = CATEGORIES[0], from = null;

  function drawFaces() {
    for (const b of cats.children) b.setAttribute('aria-pressed', String(b.textContent === cat));
    const own = [];
    if (base.set === null) {
      // a known crew model: its own face is offered first, so that face alone can be restored
      const b = el('button', 'face-opt');
      b.type = 'button';
      b.dataset.crew = '';
      b.title = base.name;
      b.setAttribute('aria-pressed', String(face === null));
      const i = el('img');
      i.src = base.small;
      i.alt = base.name;
      b.append(i);
      b.addEventListener('click', () => {
        face = null;
        for (const x of faces.children) x.setAttribute('aria-pressed', String(x === b));
      });
      own.push(b);
    }
    faces.replaceChildren(...own, ...SET.filter(s => s.category === cat).map(s => {
      const b = el('button', 'face-opt');
      b.type = 'button';
      b.dataset.face = s.id;
      b.title = s.subject;
      b.setAttribute('aria-pressed', String(s.id === face));
      const i = el('img');
      i.src = setFace(s.id).small;
      i.alt = s.subject;
      b.append(i);
      b.addEventListener('click', () => {
        face = s.id;
        for (const x of faces.children) x.setAttribute('aria-pressed', String(x === b));
      });
      return b;
    }));
  }
  cats.replaceChildren(...CATEGORIES.map(c => {
    const b = el('button', '', c);
    b.type = 'button';
    b.addEventListener('click', () => { cat = c; drawFaces(); });
    return b;
  }));

  function close() {
    if (sheet.hidden) return;
    sheet.hidden = true;
    scrim.hidden = true;
    // the cards may have been drawn again: find the portrait by id
    (root.querySelector(`.member[data-id="${CSS.escape(id)}"] .por`) ?? (from?.isConnected ? from : null) ?? root.querySelector('.dos .big'))?.focus();
  }
  async function send(look) {
    save.disabled = back.disabled = true;
    said.textContent = '';
    try {
      await invoke('set_look', { id, look });
      setLooks(await invoke('looks').catch(() => null));
      await onSaved?.();
      close();
    } catch (e) {
      said.textContent = String(e);
    } finally {
      save.disabled = back.disabled = false;
    }
  }
  save.addEventListener('click', () => {
    const look = {}, n = name.value.trim(), l = line.value.trim();
    if (n && n !== base.name) look.name = n;
    if (face && face !== base.set) look.face = face;
    if (l && l !== base.line) look.line = l;
    send(Object.keys(look).length ? look : null);
  });
  back.addEventListener('click', () => send(null));
  $('.look-edit .close').addEventListener('click', close);
  scrim.addEventListener('click', close);
  // the sheet is the top layer while it is open: Esc closes only it, Tab stays inside, Enter saves
  document.addEventListener('keydown', e => {
    if (sheet.hidden) return;
    if (e.key === 'Escape') { e.preventDefault(); e.stopImmediatePropagation(); close(); }
    else if (e.key === 'Enter' && (e.target === name || e.target === line) && !e.isComposing) { e.preventDefault(); save.click(); }
    else if (e.key === 'Tab') {
      const items = [...sheet.querySelectorAll('input, textarea, button')].filter(x => !x.hidden && !x.disabled);
      const i = items.indexOf(document.activeElement);
      if (i < 0 || (e.shiftKey && i === 0) || (!e.shiftKey && i === items.length - 1)) {
        e.preventDefault();
        items[e.shiftKey ? items.length - 1 : 0].focus();
      }
    }
  }, true);
  // the line is one line: a pasted line break becomes a space
  line.addEventListener('input', () => { if (/[\r\n]/.test(line.value)) line.value = line.value.replace(/\s*[\r\n]+\s*/g, ' '); });

  return {
    open(modelId, opener) {
      id = modelId;
      from = opener ?? document.activeElement;
      base = baseOf(id);
      const c = crewOf(id);
      face = faceIdOf(c.face);
      cat = SET.find(s => s.id === face)?.category ?? CATEGORIES[0];
      name.value = c.name !== base.name ? c.name : '';
      name.placeholder = base.name || short(id);
      line.value = c.line;
      said.textContent = '';
      back.hidden = !c.own;
      drawFaces();
      scrim.hidden = false;
      sheet.hidden = false;
      name.focus();
    },
  };
}
