// A small syntax colouring for the code view, one line at a time: comments, strings,
// numbers and keywords. File text is untrusted, so it only ever becomes text nodes.
const KW = {
  rust: 'as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while',
  js: 'async await break case catch class const continue debugger default delete do else export extends false finally for from function if import in instanceof interface let new null of return static super switch this throw true try type typeof undefined var void while yield',
  python: 'and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return True try while with yield',
  go: 'break case chan const continue default defer else fallthrough false for func go goto if import interface map nil package range return select struct switch true type var',
  sh: 'case do done elif else esac exit export fi for function if in local return then until while',
  toml: 'true false',
  json: 'true false null',
};
const STR = { d: String.raw`"(?:[^"\\]|\\.)*"?`, s: String.raw`'(?:[^'\\]|\\.)*'?`, b: '`(?:[^`\\\\]|\\\\.)*`?' };
const LANGS = {
  rust: ['//.*', [STR.d, String.raw`'(?:[^'\\]|\\.)'`]],
  js: ['//.*', [STR.d, STR.s, STR.b]],
  python: ['#.*', [STR.d, STR.s]],
  go: ['//.*', [STR.d, STR.b, String.raw`'(?:[^'\\]|\\.)'`]],
  sh: [String.raw`(?:^|(?<=\s))#.*`, [STR.d, STR.s]],
  toml: ['#.*', [STR.d, STR.s]],
  json: [null, [STR.d]],
};
const RE = Object.fromEntries(Object.entries(LANGS).map(([l, [c, s]]) => [l, new RegExp(
  [c ? `(${c})` : '()', `(${s.join('|')})`, `\\b(${KW[l].split(' ').join('|')})\\b`, String.raw`\b(\d[\d_]*(?:\.\d+)?)\b`].join('|'), 'g')]));
const EXT = { rs: 'rust', js: 'js', mjs: 'js', cjs: 'js', jsx: 'js', ts: 'js', tsx: 'js', py: 'python', go: 'go', sh: 'sh', bash: 'sh', zsh: 'sh', toml: 'toml', json: 'json' };

export function langOf(path) {
  const m = /\.([a-z]+)$/i.exec(path || '');
  return (m && EXT[m[1].toLowerCase()]) || null;
}

/* `text` coloured as `lang` (plain when it is not one of ours); lines are coloured on their own */
export function highlight(text, lang) {
  const f = document.createDocumentFragment();
  const re = RE[lang];
  String(text).split('\n').forEach((line, i) => {
    if (i) f.append('\n');
    if (!re) return f.append(line);
    let last = 0;
    for (const m of line.matchAll(re)) {
      if (!m[0]) continue;
      if (m.index > last) f.append(line.slice(last, m.index));
      const s = document.createElement('span');
      s.className = m[1] ? 'c' : m[2] ? 's' : m[3] ? 'k' : 'n';
      s.textContent = m[0];
      f.append(s);
      last = m.index + m[0].length;
    }
    if (last < line.length) f.append(line.slice(last));
  });
  return f;
}
