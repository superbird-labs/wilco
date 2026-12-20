// The crew: a name, a portrait and a character line per model, matched by id prefix.
// A model with no known face gets a stable one from the set; the person can change name, face and line.
import { SET } from './set.js';
const face = k => new URL(`./art/crew-${k}.webp`, import.meta.url).href;

export const CREW = {
  'minicpm5': { name: 'MiniCPM5', face: face('minicpm5'), line: 'The marshal. Steady, the one you ask first.' },
  'qwen3.6': { name: 'Qwen3.6', face: face('qwen36'), line: 'The old sheriff. Slow, careful, misses nothing.' },
  'gemma-4-26b': { name: 'Gemma 4 26B', face: face('gemma26'), line: 'The tracker. Reads a photo down to the small print.' },
  'inkling': { name: 'Inkling', face: face('inkling'), line: 'The mapmaker. Sees, then reasons it out.' },
  'lfm3-1.7b': { name: 'LFM3', face: face('lfm3'), line: 'The courier. Quick and light.' },
  'nanbeige': { name: 'Nanbeige', face: face('nanbeige'), line: 'The stable hand. Quick, and always ready.' },
  'gemma-4-e2b': { name: 'Gemma 4 E2B', face: face('gemmae2b'), line: 'The saloon keeper. Easy to talk to.' },
  'cohere-transcribe': { name: 'Cohere Transcribe', face: face('cohere'), line: 'The telegraph clerk. Writes down every word.' },
  'kokoro': { name: 'Kokoro', face: face('kokoro'), line: 'The singer. Reads anything out loud.' },
  'flux': { name: 'FLUX', face: face('flux'), line: 'The painter. Draws from a few words.' },
  'lfm3-omni': { name: 'LFM3 Omni', face: face('omni'), line: 'The robot. Hears you and answers aloud.' },
};
// the small face crop beside each portrait, readable at 20-32px (added apart so the entries stay as on the app branch)
for (const c of Object.values(CREW)) c.small = c.face.replace('/crew-', '/face-');

const KEYS = Object.keys(CREW).sort((a, b) => b.length - a.length);

const BY = new Map(SET.map(s => [s.id, s]));

/** Frozen: automatic picks never move, so faces added to the set later are only ever chosen by hand. */
export const PICKS = SET.slice(0, 119).map(s => s.id);

/** The same model under another quant, part number or repo suffix keeps one key. */
function keyOf(id) {
  return String(id || '').toLowerCase()
    .replace(/^.*\//, '')
    .replace(/-\d{5}-of-\d{5}$/, '')
    .replace(/-gguf$/, '')
    .replace(/[-_.](ud[-_.])?(i?q\d\w*|f16|f32|bf16|mxfp4\w*)$/, '');
}

/** The set id picked for a model id: FNV-1a 32-bit over the key's UTF-16 units, modulo the frozen picks. */
export function pickOf(id) {
  let h = 2166136261;
  for (const u of keyOf(id)) for (let i = 0; i < u.length; i++) { h ^= u.charCodeAt(i); h = Math.imul(h, 16777619) >>> 0; }
  return PICKS[h % PICKS.length];
}

export const setFace = setId => ({
  face: new URL(`./art/set/${setId}-portrait.webp`, import.meta.url).href,
  small: new URL(`./art/set/${setId}-face.webp`, import.meta.url).href,
});

let LOOKS = {};
/** The person's own looks, by exact model id: { name?, face?, line? }. */
export function setLooks(map) { LOOKS = map && typeof map === 'object' ? map : {}; }

/** The crew entry for a model id (longest matching prefix, any case), else the face picked from the set. `set` is the picked set id, or null for the known crew. */
export function baseOf(id) {
  const s = String(id || '').toLowerCase().replace(/^.*\//, '');
  const k = KEYS.find(p => s.startsWith(p));
  if (k) return { ...CREW[k], set: null };
  const pick = BY.get(pickOf(id));
  return { name: '', ...setFace(pick.id), line: pick.line, set: pick.id };
}

// a hand-edited config can hold anything: trim, cap, and ignore control or bidi characters
const ODD = /[\p{Cc}\u202A-\u202E\u2066-\u2069\u2028\u2029]/u;
const clean = (v, max) => {
  if (typeof v !== 'string') return '';
  const t = v.trim();
  return t && !ODD.test(t) ? [...t].slice(0, max).join('') : '';
};

/** What to show for a model id: its base look with the person's own choices on top. */
export function crewOf(id) {
  const b = baseOf(id);
  const l = Object.hasOwn(LOOKS, id) && LOOKS[id] ? LOOKS[id] : {};
  const face = typeof l.face === 'string' && BY.has(l.face) ? l.face : null;
  const name = clean(l.name, 40), line = clean(l.line, 140);
  return { ...b, ...(face ? setFace(face) : {}), name: name || b.name, line: line || b.line, own: !!(name || face || line) };
}
