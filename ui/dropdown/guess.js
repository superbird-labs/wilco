// The guess (spec 5.9): what to do with words typed or said, by rules, cheap and predictable.
// In Ask, "draw me…" draws and "read this aloud" reads; in Draw, a question is asked.

const LEAD = String.raw`^(?:(?:ok(?:ay)?|now|and|so|hey|please)[\s,]+)*(?:(?:can|could|would|will) you\s+)?(?:please\s+)?`;
const KIND = String.raw`(?:(?:a|an|the|some)\s+)?(?:picture|image|drawing|painting|sketch|illustration)s?\s+of\s+`;
const DRAW = [
  // "draw conclusions", "sketch out a plan", "draw up a contract" are not pictures
  new RegExp(`${LEAD}(?:draw|paint|sketch)\\b(?!\\s+(?:out|up|conclusions?)\\b)\\s*(?:me\\s+|us\\s+)?(?:${KIND})?(.+)$`, 'is'),
  new RegExp(`${LEAD}(?:make|create|generate)\\s+(?:me\\s+|us\\s+)?${KIND}(.+)$`, 'is'),
];
const SPEAK = new RegExp(`${LEAD}read\\s+(?:this|that|it)?\\s*(?:out\\s+loud|aloud)\\b[\\s:,.!?-]*(.*)$`, 'is');
// in Draw, "what a beautiful sunset" is a picture: only a question mark makes it a question
const QUESTION = /\?\s*$/;

const subject = s => s.trim().replace(/[\s.!?,]+$/, '').replace(/(?:^|,?\s+)please$/i, '');

/** { mode: 'ask' | 'draw' | 'speak', text }: `text` is the picture's subject, or the words to read */
export function guess(words, pick = 'ask') {
  const t = words.trim();
  const drawn = DRAW.map(re => subject(t.match(re)?.[1] ?? '')).find(Boolean);
  if (pick === 'draw') return QUESTION.test(t) && !drawn ? { mode: 'ask', text: t } : { mode: 'draw', text: drawn || t };
  const read = t.match(SPEAK);
  if (read) return { mode: 'speak', text: subject(read[1]) };
  return drawn ? { mode: 'draw', text: drawn } : { mode: 'ask', text: t };
}

/** a question about the picture: it names the picture, or how it looks, not just "it" or "this" */
export function aboutPicture(q) {
  return /\b(?:this|that|the|your|my)\s+(?:\w+\s+)?(?:picture|image|drawing|painting|sketch|photo)s?\b|\bdescribe\s+(?:it|this|that)\b|\blooks?\s+like\b|\b(?:it|this|that)\s+looks\b|\bcolou?rs?\b|\bsee\s+in\s+(?:it|this|that)\b/i.test(q);
}
