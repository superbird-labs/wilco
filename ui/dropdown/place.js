// Where the card opens: just under the desktop's bar, beneath the click that
// opened it, always fully on screen. The app asks the desktop; without an
// answer the card keeps its place at the top right.
const GAP = 8;

export function placeCard(card, invoke) {
  async function place() {
    let p = null;
    try { p = await invoke('panel_place'); } catch { /* not on Hyprland */ }
    const root = document.documentElement.style;
    if (p?.bar > 0) root.setProperty('--bar', `${p.bar + GAP}px`);
    if (p?.x != null) {
      const w = card.offsetWidth, max = innerWidth - w - GAP;
      card.style.left = `${Math.round(Math.max(GAP, Math.min(p.x - w / 2, max)))}px`;
      card.style.right = 'auto';
    } else {
      card.style.left = '';
      card.style.right = '';
    }
  }
  addEventListener('focus', place);
  return place();
}
