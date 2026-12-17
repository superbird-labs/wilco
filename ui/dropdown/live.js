// The live strands: thin pen lines that move with the machine at work, through
// the same flow field as the answer traces. Listening, they gather toward the
// middle as you talk; speaking, ripples run outward with the voice. Thinking (in a
// call only) is one slow strand with the red pen running along it; in the field the
// trail shows thinking and writing instead. On the call's tape (`look`) the band is one red
// wave across a hairline, and thinking is the pen writing across the answer's line, a dashed
// guide ahead of it. Nothing runs when nothing works.
import { flow } from './trace.js';

const STRANDS = 7;

export function setupLive(canvas, card, reduce) {
  let mode = null, look = '', raf = 0, last = 0;
  let level = 0, target = 0;          // eased loudness, and the latest heard
  let phase = 0, lag = 0, clock = 0;   // clock: ms the strands have run, for the thinking pen
  const seed = 1.7;
  let x = null, w = 0, h = 0;
  let RED, DEEP, PAPER;
  const colors = () => {
    const c = getComputedStyle(document.documentElement), v = n => c.getPropertyValue(n).trim();
    [RED, DEEP, PAPER] = [v('--red'), v('--red-deep'), v('--ink')];
  };

  function size() {
    const r = canvas.getBoundingClientRect(), d = devicePixelRatio || 1;
    w = r.width; h = r.height;
    canvas.width = Math.round(w * d); canvas.height = Math.round(h * d);
    x = canvas.getContext('2d'); x.setTransform(d, 0, 0, d, 0, 0);
    colors();
  }

  // the points of one strand across the band; `k` its place among the others, -1..1
  function strand(k, i, spread, amp, outward) {
    const mid = h / 2, pts = [], ph = phase - lag;
    for (let px = 0; px <= w + 0.5; px += 3) {
      const u = px / w, ends = Math.sin(Math.PI * u) ** 0.7;       // strands meet at the edges
      // louder: tighter ripples; speaking, they leave the middle (smoothly, never a kink there)
      const tight = 1.2 + level * 2.4;
      const along = outward ? Math.hypot(px - w / 2, 24) * tight - ph * 110 + i * 40 : px * tight + ph * 40;
      const a = flow(along, i * 37 + ph * 14, seed + i * 0.31);
      pts.push([px, mid + k * spread * ends + Math.sin(a) * amp * ends]);
    }
    return pts;
  }

  // a pen line, not a hairline: a ribbon whose width follows a broad nib held at 40 degrees,
  // thin at the ends, with a slight wobble of ink along it
  // `a`..`b`: only that stretch of the points (the pen's head), thin at its own ends
  function ink(pts, wid, wob, a = 0, b = pts.length) {
    const n = b - a; if (n < 2) return;
    const L = [], R = [];
    for (let j = a; j < b; j++) {
      const p = pts[Math.max(a, j - 1)], q = pts[Math.min(b - 1, j + 1)], dx = q[0] - p[0], dy = q[1] - p[1], d = Math.hypot(dx, dy) || 1;
      const nib = 0.35 + 0.65 * Math.abs(Math.sin(Math.atan2(dy, dx) - 0.7)) / 0.64;
      const hw = wid / 2 * Math.min(1.5, nib) * Math.sin(Math.PI * (j - a) / (n - 1)) ** 0.45 * (1 + 0.14 * Math.sin(j * 0.9 + wob) * Math.sin(j * 0.23 + wob * 2));
      L.push([pts[j][0] - dy / d * hw, pts[j][1] + dx / d * hw]); R.push([pts[j][0] + dy / d * hw, pts[j][1] - dx / d * hw]);
    }
    x.beginPath();
    L.forEach(([px, py], j) => j ? x.lineTo(px, py) : x.moveTo(px, py));
    for (let j = R.length - 1; j >= 0; j--) x.lineTo(R[j][0], R[j][1]);
    x.closePath(); x.fill();
  }

  // the site's Echo: deep-red copies stepped down-left, behind the line itself
  const ECHO = [[2, 0.38], [1, 0.85], [0, 1]];
  // `build` makes the points; each Echo copy is made a beat behind (the mockup's t - c*40)
  function line(build, wid, wob, color, alpha) {
    for (const [c, ea] of ECHO) {
      lag = c * 0.04 * (0.35 + level * 2.2);
      const pts = build();
      lag = 0;
      x.save(); x.translate(-c * 2.5, c * 2.5);
      x.fillStyle = c ? DEEP : color; x.globalAlpha = alpha * ea;
      ink(pts, wid, wob);
      x.restore();
    }
  }

  const smooth = (a, b, v) => { v = Math.min(1, Math.max(0, (v - a) / (b - a))); return v * v * (3 - 2 * v); };
  // thinking (s9-voice): one slow paper strand over its deep-red Echo, the red pen running along it
  function think() {
    const room = h * 0.36, ph = clock / 1000 * 0.25, pen = (clock / 2400) % 1, pts = [];
    for (let px = 0; px <= w + 0.5; px += 3) {
      const ends = Math.sin(Math.PI * px / w) ** 0.7;
      pts.push([px, h / 2 + Math.sin(flow(px * 1.2 + ph * 40, ph * 14, 2.3)) * room * 0.55 * ends]);
    }
    for (const [c, ea] of [[2, 0.38], [1, 0.85]]) {
      x.save(); x.translate(-c * 2.5, c * 2.5);
      x.fillStyle = DEEP; x.globalAlpha = ea * 0.8; ink(pts, 2, 3);
      x.restore();
    }
    x.fillStyle = PAPER; x.globalAlpha = 0.8; ink(pts, 2.2, 3);
    const n = pts.length, e = Math.round(pen * n);
    x.fillStyle = RED; x.globalAlpha = smooth(0, 0.08, pen) * (1 - smooth(0.92, 1, pen));
    ink(pts, 3, 5, Math.max(0, e - Math.round(n * 0.12)), e);
    x.globalAlpha = 1;
  }

  // the tape's band (s15): one red wave across the band's hairline (the page draws that), livelier with the voice
  function wave() {
    const mid = h / 2, amp = h * 0.42 * (0.55 + 0.45 * level);
    x.globalAlpha = 1; x.strokeStyle = RED; x.lineWidth = 2.5; x.lineCap = 'round';
    x.beginPath();
    for (let px = 0; px <= w + 0.5; px += 3) {
      const u = px / w, y = mid + amp * Math.sin(u * Math.PI * 4.4 - phase * 3) * (0.75 + 0.25 * Math.sin(u * Math.PI * 3 + phase));
      px ? x.lineTo(px, y) : x.moveTo(px, y);
    }
    x.stroke();
  }
  // thinking on the tape (s15 B): a thin red pen line writing itself across, its head a dot,
  // a faint dashed guide ahead where the words will go
  function pen() {
    const mid = h / 2, head = w * (0.08 + 0.84 * ((clock / 4200) % 1)), at = px => mid + Math.sin(px / w * Math.PI * 5 + 0.6) * h * 0.28 * Math.min(1, px / 24);
    x.globalAlpha = 1; x.strokeStyle = RED; x.lineWidth = 1.75; x.lineCap = 'round';
    x.beginPath();
    for (let px = 2; px <= head; px += 2) px > 2 ? x.lineTo(px, at(px)) : x.moveTo(px, at(px));
    x.stroke();
    x.fillStyle = RED; x.beginPath(); x.arc(head, at(head), 2.5, 0, Math.PI * 2); x.fill();
    x.globalAlpha = 0.12; x.strokeStyle = PAPER; x.lineWidth = 1.5; x.setLineDash([2, 6]);
    x.beginPath(); x.moveTo(head + 6, mid); x.lineTo(w - 2, mid); x.stroke();
    x.setLineDash([]); x.globalAlpha = 1;
  }

  function paint() {
    x.clearRect(0, 0, w, h);
    if (look === 'wave') return wave();
    if (look === 'pen') return pen();
    if (mode === 'think') return think();
    const room = h * 0.36;
    for (let i = 0; i < STRANDS; i++) {
      const k = (i - (STRANDS - 1) / 2) / ((STRANDS - 1) / 2), near = (1 - Math.abs(k)) ** 1.5;
      const build = mode === 'listen' ? () => strand(k, i, room * (1 - 0.8 * level), 2 + level * room * 0.9, false)
        : () => strand(k, i, room * (0.55 + 0.45 * level), 3 + level * room * 1.6, true);
      line(build, 1 + 1.1 * near, i * 1.7, mode === 'listen' ? RED : PAPER, 0.3 + 0.7 * near);
    }
  }

  function frame(now) {
    const dt = Math.min(64, now - (last || now));
    last = now;
    clock += dt;
    target *= Math.exp(-dt / 500);                                   // no news: back to a gentle drift
    level += (target - level) * (1 - Math.exp(-dt / 110));
    phase += dt / 1000 * (0.35 + level * 2.2);
    paint();
    raf = requestAnimationFrame(frame);
  }

  return {
    // `l`: how it looks, the strands (none), or on the tape 'wave' or 'pen'
    set(m, l = '') {
      if (m === mode && l === look) return;
      [mode, look] = [m, m ? l : ''];
      canvas.dataset.look = look;
      cancelAnimationFrame(raf); raf = 0; last = 0;
      if (!m) { delete card.dataset.live; level = target = 0; return; }
      card.dataset.live = m;
      size();
      if (reduce) { level = 0.4; clock = 1440; return paint(); }   // held still: one quiet frame, the pen part way
      raf = requestAnimationFrame(frame);
    },
    level(v) { target = Math.max(target, v); },
  };
}
