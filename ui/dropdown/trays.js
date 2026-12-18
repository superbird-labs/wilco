// A tool's tray: one at a time, above the field (s12 frame C), and the field's chip for what it holds.
import { ic, tip } from './look/icons.js';
import { el } from './now.js';

const tray = document.querySelector('.tray'), chip = document.querySelector('.tray-chip');
let chipRemove = null, kept = null;
chip.querySelector('.x').append(ic('x'));
tip(chip.querySelector('.x'), 'Remove', '');
chip.querySelector('.x').addEventListener('click', () => chipRemove?.());

/** Shows the tray headed `name` (with `icon`); `build(box)` fills it. Replaces any tray open.
 *  `keep`: what stays in sight as the tray takes room (else the start's jobs, at rest). */
export function openTray(name, build, icon = 'doc', keep = null) {
  const head = el('div', 'th'), x = el('button', 'x');
  x.type = 'button';
  x.append(ic('x'));
  tip(x, 'Close', 'Esc', 'end');
  x.addEventListener('click', closeTray);
  head.append(ic(icon), el('span', 'name', name), el('span', 'grow'), x);
  tray.replaceChildren(head);
  build(tray);
  kept = keep ?? document.querySelector('.start .jobs');
  tray.hidden = false;
  keepInSight(kept);
}

/** The tray grew (a row more): what it keeps in sight stays there. */
export function refit() {
  if (!tray.hidden) keepInSight(kept);
}

// the sheet or the start shrinks as the tray opens or grows: scrolled so `e` is not cut at the bottom
function keepInSight(e) {
  const box = e?.closest('.sheet, .start');
  if (!box?.offsetParent) return;
  const over = e.getBoundingClientRect().bottom - box.getBoundingClientRect().bottom;
  if (over > 0) box.scrollTop += Math.ceil(over);
}

/** Closes the tray; false when none was open. */
export function closeTray() {
  if (tray.hidden) return false;
  tray.hidden = true;
  tray.replaceChildren();
  return true;
}

/** The field's chip: `text` with its x, which calls `onRemove`; no text hides it. */
export function setChip(text, onRemove, icon = 'doc') {
  chip.hidden = !text;
  chipRemove = onRemove;
  if (text) chip.querySelector('.what').replaceChildren(ic(icon), text);
}
