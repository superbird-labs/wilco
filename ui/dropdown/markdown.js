// Markdown to page elements, built node by node: the model's text is never
// parsed as HTML, so a tag in an answer shows as the text it is.
// Covers what chat answers use: paragraphs, line breaks, headings, lists,
// fenced code, `code`, **bold**, *italic*. Anything else stays plain text.

const el = (tag, ...kids) => {
  const e = document.createElement(tag);
  e.append(...kids);
  return e;
};

const INLINE = /(`[^`\n]+`|\*\*[^*\n]+\*\*|__[^_\n]+__|\*[^*\s][^*\n]*\*|_[^_\s][^_\n]*_)/;

function inline(text) {
  return text.split(INLINE).filter(Boolean).map(t => {
    if (t.length > 2 && t[0] === '`') return el('code', t.slice(1, -1));
    if (t.length > 4 && (t.startsWith('**') || t.startsWith('__'))) return el('strong', ...inline(t.slice(2, -2)));
    if (t.length > 2 && (t[0] === '*' || t[0] === '_') && t.at(-1) === t[0]) return el('em', ...inline(t.slice(1, -1)));
    return document.createTextNode(t);
  });
}

function lines(ls) {
  const out = [];
  ls.forEach((l, i) => { if (i) out.push(el('br')); out.push(...inline(l.replace(/\s+$/, ''))); });
  return out;
}

export function render(text) {
  const frag = document.createDocumentFragment();
  const src = text.split('\n');
  let para = [], list = null;
  const flush = () => {
    if (para.length) frag.append(el('p', ...lines(para)));
    para = [];
    list = null;
  };
  for (let i = 0; i < src.length; i++) {
    const l = src[i];
    let m;
    if (l.trimStart().startsWith('```')) {
      flush();
      const code = [];
      while (++i < src.length && !src[i].trimStart().startsWith('```')) code.push(src[i]);
      frag.append(el('pre', el('code', code.join('\n'))));
    } else if ((m = l.match(/^#{1,6}\s+(.*)$/))) {
      flush();
      frag.append(el('h3', ...inline(m[1])));
    } else if ((m = l.match(/^\s*(?:([-*+])|(\d+)[.)])\s+(.*)$/))) {
      if (para.length) flush();
      const tag = m[1] ? 'ul' : 'ol';
      if (!list || list.tagName.toLowerCase() !== tag) frag.append((list = el(tag)));
      list.append(el('li', ...inline(m[3])));
    } else if (!l.trim()) {
      flush();
    } else {
      list = null;
      para.push(l);
    }
  }
  flush();
  return frag;
}
