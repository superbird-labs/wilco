// The pen trace: a flow field seeded by a run, so every sheet looks different.
const css = n => getComputedStyle(document.documentElement).getPropertyValue(n).trim();

function ctx(canvas) {
  const r = canvas.getBoundingClientRect(), d = devicePixelRatio || 1;
  canvas.width = r.width * d; canvas.height = r.height * d;
  const x = canvas.getContext('2d'); x.scale(d, d);
  return { x, w: r.width, h: r.height };
}

export function clear(canvas) { const { x, w, h } = ctx(canvas); x.clearRect(0, 0, w, h); }

/** The direction of the flow field at a point: the answer traces and the live strands share it. */
export const flow = (px, py, seed) =>
  (Math.sin(px * 0.011 + seed) * Math.cos(py * 0.013 - seed * 0.7) + Math.sin((px + py) * 0.006 + seed * 1.3) * 0.6) * Math.PI;

function rng(seed) { let s = seed * 9301 + 49297; return () => (s = (s * 9301 + 49297) % 233280) / 233280; }

/** Draws the trace of `seed` on `canvas`, a few lines a frame when `animate`. */
export function trace(canvas, seed, animate, { count = 90, alpha = 0.22 } = {}) {
  const { x, w, h } = ctx(canvas);
  const R = rng(seed), lines = [];
  for (let i = 0; i < count; i++) {
    let px = w * 0.1 + R() * w * 0.8, py = h * 0.1 + R() * h * 0.8;
    const pts = [[px, py]];
    for (let k = 0; k < 55; k++) {
      const a = flow(px, py, seed);
      px += Math.cos(a) * 2.2; py += Math.sin(a) * 2.2;
      if (px < w * 0.06 || px > w * 0.94 || py < h * 0.06 || py > h * 0.94) break;
      pts.push([px, py]);
    }
    lines.push(pts);
  }
  x.strokeStyle = css('--color-pen'); x.lineWidth = 0.7; x.globalAlpha = alpha;
  let i = 0;
  const step = () => {
    for (const end = Math.min(lines.length, i + (animate ? 3 : lines.length)); i < end; i++) {
      x.beginPath(); lines[i].forEach(([a, b], k) => (k ? x.lineTo(a, b) : x.moveTo(a, b))); x.stroke();
    }
    if (i < lines.length) requestAnimationFrame(step);
  };
  step();
}
