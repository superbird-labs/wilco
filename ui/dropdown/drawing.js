// Draw: the picture is hatched in pen while the card draws it, row by row,
// denser where it is darker; then the picture itself, saved in Pictures.
// Pictures arrive as PNG data and go on the page only as images.
import { makeTrail, speaker } from './trail.js';

const CELL = 7;                 // one hatch cell, in CSS pixels
const STROKES = [[0.2, 0.8], [0.45, 0.55], [0.7, 0.3]];   // where each of up to 3 strokes sits in a cell
// the same small waver for a cell on every frame, so the hatching never shimmers
const waver = (c, r, k) => (Math.sin(c * 12.9898 + r * 78.233 + k * 37.719) * 43758.5453 % 1) * 0.9;

export function setupDrawing({ invoke, Channel, busy, foot, show, before = () => {}, onPiece = () => {}, after = () => {}, extra = () => ({}), drawer = () => null, fixFor = () => null }) {
  const $ = s => document.querySelector(s);
  const card = $('.card'), figure = $('.drawing'), hatch = $('#hatch');
  const img = figure.appendChild(document.createElement('img'));   // the finished picture
  img.hidden = true;
  let me = null;               // the picture being drawn: { prompt, done, path }

  function pen() { return getComputedStyle(document.documentElement).getPropertyValue('--color-pen').trim() || '#2b45c4'; }

  // luminance grid of a preview frame, cols x rows, 0 black .. 1 white
  function shades(image, cols, rows) {
    const c = document.createElement('canvas'); c.width = cols; c.height = rows;
    const x = c.getContext('2d', { willReadFrequently: true });
    x.drawImage(image, 0, 0, cols, rows);
    const d = x.getImageData(0, 0, cols, rows).data, out = new Float32Array(cols * rows);
    let lo = 1, hi = 0;
    for (let i = 0; i < out.length; i++) {
      out[i] = (0.2126 * d[i * 4] + 0.7152 * d[i * 4 + 1] + 0.0722 * d[i * 4 + 2]) / 255;
      lo = Math.min(lo, out[i]); hi = Math.max(hi, out[i]);
    }
    // early frames are mostly mid-grey: stretch each frame to its own range so its shapes show
    const span = Math.max(hi - lo, 0.15);
    for (let i = 0; i < out.length; i++) out[i] = (out[i] - lo) / span;
    return out;
  }

  function size() {
    const r = hatch.getBoundingClientRect(), dpr = devicePixelRatio || 1;
    hatch.width = Math.round(r.width * dpr); hatch.height = Math.round(r.height * dpr);
    const x = hatch.getContext('2d'); x.setTransform(dpr, 0, 0, dpr, 0, 0);
    return { x, w: r.width, h: r.height };
  }

  // hatch the frame down to `upto` (0..1 of the height)
  function drawHatch(image, upto) {
    const { x, w, h } = size();
    const cols = Math.max(1, Math.floor(w / CELL)), rows = Math.max(1, Math.floor(h / CELL));
    const g = shades(image, cols, rows), shown = Math.ceil(rows * upto);
    x.clearRect(0, 0, w, h);
    x.strokeStyle = pen(); x.lineWidth = 1; x.lineCap = 'round';
    x.beginPath();
    for (let r = 0; r < shown; r++) {
      for (let c = 0; c < cols; c++) {
        const dark = 1 - g[r * cols + c];
        const strokes = Math.floor(Math.pow(dark, 1.5) * (STROKES.length + 0.99));
        const px = c * CELL, py = r * CELL;
        for (let k = 0; k < strokes; k++) {
          const [a, b] = STROKES[k], j = waver(c, r, k);
          x.moveTo(px + a * CELL + j, py + CELL); x.lineTo(px + b * CELL + CELL * 0.3 - j, py);
        }
        // the darkest cells are crossed the other way
        if (dark > 0.85) { x.moveTo(px, py + CELL * 0.2); x.lineTo(px + CELL, py + CELL * 0.8); }
      }
    }
    x.stroke();
  }

  function load(b64) {
    return new Promise(ok => {
      const i = new Image();
      i.onload = () => ok(i);
      i.onerror = () => ok(null);          // a damaged frame is skipped
      i.src = `data:image/png;base64,${b64}`;
    });
  }

  // `asked`: the words as typed or said, kept on the card and in the conversation;
  // `did`: what was made of them ("Drawing: a fox"), when the guess changed them
  function start(prompt, asked = prompt, did = '') {
    before();
    const on = new Channel();
    const job = { prompt, asked, done: false, path: null, frame: 0 };
    me = job;
    $('.me').textContent = asked;
    $('.turn .by').textContent = did;
    $('.answer').textContent = '';
    img.hidden = true; img.removeAttribute('src');
    figure.hidden = false;
    hatch.hidden = false;
    size().x.clearRect(0, 0, hatch.width, hatch.height);
    card.dataset.kind = 'draw';
    job.trail = makeTrail($('.turn .trail'), $('.turn .done'));
    speaker($('.turn .who'), drawer(), 'The drawing engine');
    show('drawing');
    busy('draw', true);
    foot('Drawing', 'Starting');
    on.onmessage = async piece => {
      if (me !== job || job.done) return;
      onPiece(piece);
      if (piece.kind === 'Waiting') {
        waiting(job.trail, piece.text);
        return foot('Drawing', piece.text);
      }
      if (piece.kind === 'Step') {
        foot('Drawing', `Step ${piece.done} of ${piece.total}`);
        job.trail.step('draw', { text: `Drawing, step ${piece.done} of ${piece.total}`, doneText: 'Drew the picture', pct: piece.done / piece.total * 100 });
        if (!piece.preview) return;
        const n = ++job.frame;
        const image = await load(piece.preview);
        if (image && me === job && !job.done && n === job.frame) drawHatch(image, piece.done / piece.total);
        return;
      }
      end(job, piece);
    };
    invoke('draw', { prompt, asked, on, ...extra() }).catch(e => end(job, { kind: 'Failed', text: String(e) }));
  }

  function end(job, piece) {
    if (job.done) return;
    job.done = true;
    busy('draw', false);
    // stopped by the person is not a failure
    const error = piece.kind === 'Done' || piece.text === 'Stopped.' ? null : piece.text;
    job.trail.end(error, fixFor(error));
    show('drawn');
    if (piece.kind === 'Done') {
      job.path = piece.path;
      img.src = `data:image/png;base64,${piece.image}`;
      img.alt = job.prompt;
      img.hidden = false;
      hatch.hidden = true;
      card.dataset.drawn = 'yes';
      const by = $('.turn .by');
      by.textContent = by.textContent.replace(/^Drawing:/, 'Drew:');
      foot('Drawn', 'Saved in Pictures');
    } else {
      // stopped by the person is not a failure
      card.dataset.drawn = piece.text === 'Stopped.' ? 'stopped' : 'no';
      $('.answer').textContent = piece.text;
      foot('Not drawn', piece.text);
    }
    after(job, piece);
  }

  // what the engine says while it gets ready, as steps: the engine waking, the model loading, the rest
  function waiting(trail, text) {
    if (/drawing engine/.test(text)) return trail.step('wake', { key: 'engine', text, doneText: 'Woke the drawing engine' });
    if (/^Loading/.test(text)) return trail.step('load', { key: text, text, doneText: 'Loaded the drawing model' });
    trail.step(/^Reading/.test(text) ? 'read' : 'draw', { key: text, text });
  }

  $('#open').addEventListener('click', () => me?.path && invoke('open_picture', { path: me.path }).catch(e => foot('Not opened', String(e))));
  $('#again').addEventListener('click', () => card.dataset.state === 'drawn' && me && start(me.prompt, me.asked));

  return {
    start,
    get active() { return !!me && !me.done; },
    get path() { return me?.path; },
    stop() { if (me && !me.done) invoke('stop_draw'); },
    clear() { me = null; figure.hidden = true; delete card.dataset.kind; delete card.dataset.drawn; },
  };
}
