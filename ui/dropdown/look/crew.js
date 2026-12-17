// The crew: a name, a portrait and a character line per model, matched by id prefix.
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

/** The crew entry for a model id (longest matching prefix, any case), or no name, no face and no line. */
export function crewOf(id) {
  const s = String(id || '').toLowerCase();
  const k = KEYS.find(p => s.startsWith(p));
  return k ? CREW[k] : { name: '', face: null, small: null, line: '' };
}
