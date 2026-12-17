// The Superbird wing mark.
const NS = 'http://www.w3.org/2000/svg';

export function wing() {
  const svg = document.createElementNS(NS, 'svg');
  svg.setAttribute('class', 'wing');
  svg.setAttribute('viewBox', '20 127 49 42');
  svg.setAttribute('aria-hidden', 'true');
  const p = document.createElementNS(NS, 'polygon');
  p.setAttribute('points', '62.5 129.7 22.3 160.5 22.3 162.8 39 162.8 42.2 158.6 35.5 158.6 58 138.3 60.9 138.3 38.4 167.4 46.8 167.4 66.4 134.3 66.3 129.7');
  svg.append(p);
  return svg;
}

/** Play the takeoff once; the class comes off when the animation ends. */
export function takeoff(el) {
  // reduced motion: no flight, and no class left waiting for an animation that never runs
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  el.classList.add('go');
  el.addEventListener('animationend', () => el.classList.remove('go'), { once: true });
}
