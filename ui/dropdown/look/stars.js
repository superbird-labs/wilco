// A sky of fixed stars for `el`, from a seed; the same seed paints the same sky. CSP forbids style="",
// so it goes in as a custom property that .stars paints. Nothing moves.
export function stars(el, seed, n = 70) {
  let r = seed;
  const R = () => (r = (r * 9301 + 49297) % 233280) / 233280;
  let g = '';
  for (let i = 0; i < n; i++) {
    const x = (R() * 100).toFixed(1), y = (R() * 100).toFixed(1), a = (.15 + R() * .5).toFixed(2), red = R() < .12;
    const s = R() < .9 ? 1 : 1.6;
    g += `radial-gradient(${s}px ${s}px at ${x}% ${y}%, ${red ? `rgb(224 72 61 / ${a})` : `rgb(247 246 242 / ${a})`}, transparent),`;
  }
  el.style.setProperty('--sky', g + 'radial-gradient(120% 60% at 85% 0%, rgb(120 30 22 / .22), transparent 60%)');
}
