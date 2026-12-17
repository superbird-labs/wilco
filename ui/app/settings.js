// Settings: General (starting, shortcuts, memory, Quit), Memory, Pictures, Privacy, About.
// Voice is drawn by app.js. Paths and names from the backend go in as text only.
import { icl } from './icons.js';

const $ = s => document.querySelector(s);
const $$ = s => [...document.querySelectorAll(s)];
const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); e.append(...kids); return e; };
const TABS = ['general', 'voice', 'memory', 'pictures', 'privacy', 'about'];
const size = b => b >= 2 ** 30 ? `${(b / 2 ** 30).toFixed(1)} GB` : b >= 2 ** 20 ? `${(b / 2 ** 20).toFixed(1)} MB` : `${Math.ceil(b / 1024)} KB`;
const plural = (n, one) => `${n} ${one}${n === 1 ? '' : 's'}`;
// "SUPER + SHIFT + A" as keys: Super, Shift, A
const keyWords = k => k.split(' + ').map(w => w.length > 1 ? w[0] + w.slice(1).toLowerCase() : w);

const SLEEP = { 5: 'after five quiet minutes', 10: 'after ten quiet minutes', 30: 'after thirty quiet minutes', 60: 'after a quiet hour' };
/** The dossier's note on a tested model, from how soon models sleep (0 never). */
export const sleepNote = m => m === 0 ? 'Testing wakes it; it stays awake until you unload it.'
  : `Testing wakes it; it sleeps again ${SLEEP[m] ?? 'after a while quiet'}.`;

export function setupSettings({ invoke, onVoice }) {
  let s = null, capturing = null;
  const say = t => { $('.settings-page .said').textContent = t; };
  const tell = e => say(String(e));
  for (const a of $$('.settings-page [data-icl]')) a.prepend(icl(a.dataset.icl));

  async function load() {
    s = await invoke('settings').catch(e => { tell(e); return null; });
    if (s) draw();
  }
  function draw() {
    const auto = $('#autostart');
    auto.setAttribute('aria-checked', String(!!s.autostart));
    for (const b of $$('.settings-page .keys')) drawKeys(b, s[b.dataset.which]);
    $('#sleep').value = String(s.sleep_minutes);
    $('#at-once').value = String(s.models_at_once);
    $('.pics-dir').textContent = s.pictures_dir;
    $('.old-pics').hidden = !s.old_pictures;
    $('.old-dir').textContent = s.old_pictures ? `From ${s.old_pictures}, where Wilco saved them under its old name. A picture with a name already here stays where it is.` : '';
    $('.kept-sessions').textContent = s.sessions ? `${plural(s.sessions, 'session')}, ${size(s.sessions_bytes)}` : 'None kept';
    $('#clear').hidden = !s.sessions;
    $('.kept-pictures').textContent = s.pictures ? `${plural(s.pictures, 'picture')}, ${size(s.pictures_bytes)}, in ${s.pictures_dir}` : `None yet. They go in ${s.pictures_dir}`;
    $('.where').replaceChildren(...[['Sessions', s.sessions_dir], ['Pictures', s.pictures_dir], ['Settings', s.config_file]]
      .map(([k, v]) => el('div', { className: 'opt' }, el('dt', { textContent: k }), el('dd', { textContent: v }))));
    $('.version').textContent = `Wilco ${s.version}`;
  }
  function drawKeys(b, keys) {
    if (capturing === b) return b.replaceChildren(el('span', { className: 'wait', textContent: 'Press the keys…' }));
    b.replaceChildren(...(keys ? keyWords(keys).map(w => el('kbd', { textContent: w })) : [el('span', { className: 'unset', textContent: 'Not set' })]));
  }

  /* Start with the computer: the switch shows what the file says after the change */
  $('#autostart').addEventListener('click', async e => {
    const b = e.currentTarget, on = b.getAttribute('aria-checked') !== 'true';
    b.disabled = true;
    try {
      await invoke('set_autostart', { on });
      say(on ? 'Wilco starts with the computer.' : 'Wilco no longer starts with the computer.');
    } catch (err) { tell(err); }
    b.disabled = false;
    await load();
  });

  /* a shortcut: click, then press the keys; Backspace takes it away, Esc keeps it */
  for (const b of $$('.settings-page .keys')) {
    b.addEventListener('click', () => { capturing = b; $('.keys-hint').hidden = false; drawKeys(b); });
    b.addEventListener('blur', () => { if (capturing === b) stop(b); });
    b.addEventListener('keydown', async e => {
      if (capturing !== b) return;
      e.preventDefault();
      if (e.key === 'Escape') return stop(b);
      let keys;
      if (e.key === 'Backspace' || e.key === 'Delete') keys = null;
      else {
        const key = e.code.startsWith('Key') ? e.code.slice(3) : e.code.startsWith('Digit') ? e.code.slice(5)
          : /^F\d{1,2}$/.test(e.code) ? e.code : { Space: 'SPACE', Enter: 'RETURN', Tab: 'TAB', Slash: 'SLASH', Period: 'PERIOD', Comma: 'COMMA', Minus: 'MINUS', Equal: 'EQUAL' }[e.code];
        if (!key) return;  // a modifier alone: wait for the key
        if (!(e.metaKey || e.ctrlKey || e.altKey)) return say('Hold Super, Ctrl or Alt with the key.');
        keys = [e.metaKey && 'SUPER', e.ctrlKey && 'CTRL', e.altKey && 'ALT', e.shiftKey && 'SHIFT', key].filter(Boolean).join(' + ');
      }
      stop(b);
      try {
        await invoke('set_shortcut', { which: b.dataset.which, keys });
        say(keys ? `${keyWords(keys).join(' ')} now ${b.dataset.which === 'ask' ? 'opens the panel' : 'starts talking out loud'}.` : 'The shortcut is taken away.');
      } catch (err) { tell(err); }
      await load();
    });
  }
  function stop(b) {
    capturing = null;
    $('.keys-hint').hidden = true;
    drawKeys(b, s?.[b.dataset.which]);
  }

  /* how soon models sleep, how many at once: saved now, used once nothing is under way */
  for (const sel of [$('#sleep'), $('#at-once')]) sel.addEventListener('change', async () => {
    try {
      await invoke('set_engine', { sleepMinutes: Number($('#sleep').value), modelsAtOnce: Number($('#at-once').value) });
      $('.engine-hint').hidden = false;
    } catch (err) { tell(err); await load(); }
  });

  $('#quit').addEventListener('click', () => invoke('quit_app').catch(tell));

  /* Memory: what is in it now, and Unload all */
  $('#unload-all').addEventListener('click', async e => {
    const b = e.currentTarget;
    b.disabled = true;
    await invoke('unload_everything').catch(tell);
    b.disabled = false;
  });

  /* Pictures */
  $('#pick-dir').addEventListener('click', async () => {
    try {
      const dir = await invoke('pick_pictures_folder');
      if (dir) say(`Pictures go to ${dir} from now on.`);
    } catch (err) { tell(err); }
    await load();
  });
  $('#move-old').addEventListener('click', async () => {
    try {
      const r = await invoke('move_old_pictures');
      say(`Moved ${plural(r.moved, 'picture')}.${r.left ? ` ${plural(r.left, 'picture')} stayed where ${r.left === 1 ? 'it was' : 'they were'}: the name is taken here.` : ''}`);
    } catch (err) { tell(err); }
    await load();
  });

  /* Privacy: clearing every session, asked first */
  const box = $('.clear-confirm');
  const closeClear = () => { box.hidden = true; $('#clear').hidden = !s?.sessions; };
  $('#clear').addEventListener('click', () => {
    $('#clear-q').textContent = `Delete all ${plural(s.sessions, 'session')}? They are gone for good. The pictures in the pictures folder stay.`;
    $('#clear').hidden = true;
    box.hidden = false;
    $('#clear-keep').focus();
  });
  $('#clear-keep').addEventListener('click', closeClear);
  box.addEventListener('keydown', e => { if (e.key === 'Escape') { e.preventDefault(); closeClear(); } });
  $('#clear-yes').addEventListener('click', async () => {
    try {
      await invoke('clear_sessions');
      say('Every session is deleted.');
    } catch (err) { tell(err); }
    box.hidden = true;
    await load();
    window.dispatchEvent(new Event('focus'));  // the session list reads again
  });

  for (const b of $$('.settings-page [data-link]')) b.addEventListener('click', () => invoke('open_link', { which: b.dataset.link }).catch(tell));

  return {
    /** Shows section `tab` (General when unknown). */
    show(tab) {
      tab = TABS.includes(tab) ? tab : 'general';
      document.body.dataset.tab = tab;
      for (const a of $$('.settings-page .tabs a')) {
        if (a.dataset.tab === tab) a.setAttribute('aria-current', 'page'); else a.removeAttribute('aria-current');
      }
      $('.settings-page .tab-name').textContent = $(`.settings-page .tabs [data-tab="${tab}"]`).textContent;
      say('');
      if (tab === 'voice') onVoice();
      load();
    },
    /** What is in memory now, for the Memory section. */
    now(n) {
      const models = (n?.running || []).filter(t => t.kind === 'model');
      const held = models.reduce((a, t) => a + (t.gpu || 0) + (t.ram || 0), 0);
      $('.mem-now').textContent = !n ? 'Finding out what is in memory…'
        : models.length ? `${plural(models.length, 'model')} in memory${held ? `, ${size(held)}` : ''}` : 'No model is in memory.';
      $('#unload-all').disabled = !models.length;
    },
  };
}
