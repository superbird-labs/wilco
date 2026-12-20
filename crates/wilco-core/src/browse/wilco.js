// Wilco's own additions to the helpers (not from superworkspace): the checks dom.js does not
// make, the control reads and the click guard. Runs once per document in Wilco's world, right
// after dom.js, with `SW` its helpers; the page's scripts can neither see nor replace any of it.

// The element holding `n`, across open shadow roots.
const up = (n) => (n.parentNode instanceof ShadowRoot ? n.parentNode.host : n.parentElement);

// Whether `n` is `el` or inside it, across open shadow roots.
SW.within = (n, el) => {
  for (; n; n = n.parentNode instanceof ShadowRoot ? n.parentNode.host : n.parentNode) {
    if (n === el) return true;
  }
  return false;
};

// A form's named controls shadow its own properties (`<input name="action">` is `form.action`),
// so a form is read through the prototypes of this world, which the page cannot reach.
const own = (proto, key, o) => Object.getOwnPropertyDescriptor(proto, key).get.call(o);
const attr = (o, k) => Element.prototype.getAttribute.call(o, k) || '';
const cut = (s) => String(s == null ? '' : s).slice(0, 300);
const words = (s) => String(s || '').replace(/\s+/g, ' ').trim();
const formOf = (e) => {
  const f = 'form' in e ? e.form : null;
  return f instanceof HTMLFormElement ? f : e.closest('form');
};
const labelled = (e) => (e.labels && e.labels.length ? words(e.labels[0].innerText) : '');

// and every card field (cc-*), as risk.rs refuses them
const REFUSED = ['current-password', 'new-password', 'one-time-code'];
SW.masked = (e) => (getComputedStyle(e).getPropertyValue('-webkit-text-security') || 'none') !== 'none';
// A password, one-time code or card field: Wilco never types there, nor reads its value out.
SW.refused = (e) => attr(e, 'type').toLowerCase() === 'password' || SW.masked(e)
  || attr(e, 'autocomplete').toLowerCase().split(/\s+/).some((t) => REFUSED.includes(t) || t.startsWith('cc-'));
// dom.js's text, with no masked words and nothing of a refused field: innerText falls back to
// textContent, which holds a textarea's text and words drawn as dots. Uncut, for waits.
const secret = (e) => SW.masked(e) || SW.refused(e);
const spaced = (s) => s.replace(/\s+/g, ' ').trim();
SW.shown = (el) => {
  if (!(el instanceof Element) || secret(el)) return '';
  if (![...el.querySelectorAll('*')].some(secret)) return spaced(el.innerText || el.textContent || '');
  const parts = [];
  const walk = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    const p = n.parentElement;
    if (!p || p.closest('script,style,noscript,template,textarea') || secret(p)) continue;
    if (p.checkVisibility && !p.checkVisibility()) continue;
    parts.push(n.data);
  }
  return spaced(parts.join(' '));
};
SW.text = (el) => SW.shown(el).slice(0, 4000);
// dom.js finds by raw textContent: a match only its masked or refused words make is no match.
const pageByText = SW.byText;
SW.byText = (needle) => {
  const exact = needle.length > 1 && needle[0] === '"' && needle.at(-1) === '"';
  const want = spaced(exact ? needle.slice(1, -1) : needle.toLowerCase());
  return pageByText(needle).filter((el) => {
    const got = SW.shown(el);
    return exact ? got === want : got.toLowerCase().includes(want);
  });
};
const TEXTISH_NOT = ['button', 'submit', 'reset', 'image', 'checkbox', 'radio', 'file', 'hidden', 'range', 'color'];
SW.editable = (e) => e.isContentEditable || ((e.tagName === 'TEXTAREA'
  || (e.tagName === 'INPUT' && !TEXTISH_NOT.includes(attr(e, 'type').toLowerCase())))
  && !e.disabled && !e.readOnly);

// Why an element can hardly be seen, with everything that holds it (opacity and filter
// opacity multiplied), or null.
SW.faint = (el) => {
  let seen = 1;
  for (let n = el; n; n = up(n)) {
    const st = getComputedStyle(n);
    let mine = Number(st.opacity);
    for (const m of (st.filter || '').matchAll(/opacity\(([\d.]+)(%?)\)/g)) {
      mine *= Number(m[1]) / (m[2] ? 100 : 1);
    }
    seen *= mine;
    if (seen < 0.1) {
      const how = mine === 0 ? 'fully transparent' : 'almost transparent';
      return n === el ? `it is ${how}` : `it sits inside ${SW.name(n)}, which makes it ${how}`;
    }
  }
  return null;
};

// What of `el` the boxes that hide overflow leave showing: `vis` (null when nothing shows) and
// `cut`, the last box that took some of it. Only boxes in the chain of containing blocks clip:
// fixed escapes them all, absolute the static ones.
SW.showing = (el) => {
  const r = SW.bestRect(el);
  if (!r) return { vis: null, cut: null };
  let vis = { left: r.left, top: r.top, right: r.right, bottom: r.bottom }, cut = null;
  let pos = getComputedStyle(el).position;
  for (let n = up(el); n && n !== document.body && n !== document.documentElement; n = up(n)) {
    if (pos === 'fixed') break;
    const st = getComputedStyle(n);
    if (pos === 'absolute' && st.position === 'static' && st.transform === 'none') continue;
    pos = st.position;
    if (st.overflowX === 'visible' && st.overflowY === 'visible') continue;
    const b = n.getBoundingClientRect();
    const was = vis;
    vis = { left: Math.max(vis.left, b.left), top: Math.max(vis.top, b.top),
            right: Math.min(vis.right, b.right), bottom: Math.min(vis.bottom, b.bottom) };
    if (vis.left !== was.left || vis.top !== was.top || vis.right !== was.right || vis.bottom !== was.bottom) cut = n;
    if (vis.right <= vis.left || vis.bottom <= vis.top) return { vis: null, cut: n };
  }
  return { vis, cut };
};

const inside = (x, y, v) => x >= v.left && x <= v.right && y >= v.top && y <= v.bottom;

// Where to act on `el`: dom.js's `aim`, and also refused when it can hardly be seen or what
// shows of it is cut off. dom.js counts a hit on an ancestor as reaching the element, so a
// clipped one would be "clicked" on whatever clips it; here what shows decides, scrolling a box
// that can scroll.
SW.spot = (el) => {
  const faint = SW.faint(el);
  if (faint) return { error: faint };
  const a = SW.aim(el);
  if (a.scroll) return a;
  const { vis, cut } = SW.showing(el);
  const clipped = (n) => `it is cut off by ${SW.name(n)}, which hides what overflows it`;
  if (!vis && cut) {
    const scroll = SW.scrollRequest(el);
    return scroll ? { scroll } : { error: clipped(cut) };
  }
  if (!a.ok || !vis || inside(a.x, a.y, vis)) return a;
  const x = (vis.left + vis.right) / 2, y = (vis.top + vis.bottom) / 2, hit = SW.topAt(x, y);
  return hit && SW.within(hit, el) ? { ...a, x, y } : { error: clipped(cut) };
};

// A frame's owner checked in its parent at the point a click will land (x, y in the parent),
// the frame drawn w by h: why a click there would not reach the frame, or null.
SW.owner = (el, x, y, w, h) => {
  const faint = SW.faint(el);
  if (faint) return `its frame cannot be seen: ${faint}`;
  const { vis, cut } = SW.showing(el);
  if (cut && (!vis || !inside(x, y, vis))) {
    return `its frame is cut off by ${SW.name(cut)}, which hides what overflows it`;
  }
  const hit = SW.topAt(x, y);
  if (!hit || !SW.within(hit, el)) {
    return hit ? `its frame is covered by ${SW.name(hit)}` : 'its frame is outside the page';
  }
  const st = getComputedStyle(el);
  const cw = el.clientWidth - parseFloat(st.paddingLeft) - parseFloat(st.paddingRight);
  const ch = el.clientHeight - parseFloat(st.paddingTop) - parseFloat(st.paddingBottom);
  if (Math.abs(cw - w) > 1 || Math.abs(ch - h) > 1) {
    return 'its frame is drawn stretched, shrunk or turned, so where a click lands cannot be told';
  }
  return null;
};

// What the judge needs about a control, in one call.
SW.control = (el) => {
  const tag = el.tagName.toLowerCase(), kind = attr(el, 'type').toLowerCase();
  const form = formOf(el);
  const BUTTONS = 'button,input[type=submit],input[type=image],input[type=button],input[type=reset]';
  const buttons = form ? [...own(HTMLFormElement.prototype, 'elements', form)].filter((e) => e.matches(BUTTONS)) : [];
  const submit = !!form && ((tag === 'button' && own(HTMLButtonElement.prototype, 'type', el) === 'submit')
    || (tag === 'input' && (kind === 'submit' || kind === 'image')));
  const link = el.closest('a[href],area[href]');
  const label = tag === 'label' ? el : el.closest('label');
  const file = tag === 'input' && kind === 'file';
  const why = SW.check(el, true).why;
  return {
    tag, kind, autocomplete: attr(el, 'autocomplete').toLowerCase(),
    editable: SW.editable(el),
    in_form: !!form,
    form_method: !form ? '' : (submit && el.hasAttribute('formmethod') ? el.formMethod : own(HTMLFormElement.prototype, 'method', form)),
    form_action: !form ? null : (submit && el.hasAttribute('formaction') ? el.formAction : own(HTMLFormElement.prototype, 'action', form)),
    only_button: buttons.length === 1 && buttons[0] === el,
    submit,
    value: SW.refused(el) ? '' : cut(typeof el.value === 'string' ? el.value : ''),
    aria_label: cut(attr(el, 'aria-label')), title: cut(attr(el, 'title')),
    href: link ? link.href : null, download: !!link && link.hasAttribute('download'),
    frame_origin: location.origin,
    file_input: file,
    label_for_file: !file && !!label && !!label.control && label.control.type === 'file',
    masked: SW.masked(el),
    covered: why && why.includes(' covers it') ? cut(why) : null,
    labelled: cut(labelled(el)),
  };
};

// The label and value of each field of the form holding `el`, a refused field without its value.
SW.fields = (el) => {
  const form = formOf(el);
  if (!form) return [];
  const SKIP = ['hidden', 'submit', 'button', 'reset', 'image', 'file', 'checkbox', 'radio'];
  return [...own(HTMLFormElement.prototype, 'elements', form)]
    .filter((e) => e.tagName === 'TEXTAREA' || e.tagName === 'SELECT'
      || (e.tagName === 'INPUT' && !SKIP.includes(attr(e, 'type').toLowerCase())))
    .map((e) => {
      const no = SW.refused(e);
      const v = e.tagName === 'SELECT' ? (e.selectedOptions[0] ? e.selectedOptions[0].text : '') : e.value;
      const name = labelled(e) || words(attr(e, 'aria-label')) || words(attr(e, 'placeholder'))
        || words(attr(e, 'title')) || words(attr(e, 'name'));
      return [cut(name), no ? '' : cut(v), no];
    });
};

// The deepest focused element, through open shadow roots.
SW.focus = () => {
  let a = document.activeElement;
  while (a && a.shadowRoot && a.shadowRoot.activeElement) a = a.shadowRoot.activeElement;
  return a;
};

// Whether text can go into `el`: null, or 'not editable' / 'refused'.
SW.typeable = (el) => (!SW.editable(el) ? 'not editable' : SW.refused(el) ? 'refused' : null);

// look: every refused field drawn as nothing while the picture is taken, then put back as it was,
// so a code or card number the person typed by hand never reaches a picture.
const COVER = ['-webkit-text-security', 'color', '-webkit-text-fill-color'];
const covered = new Map();
SW.cover = (on) => {
  for (const [e, was] of covered) {
    for (const [k, v, p] of was) e.style.setProperty(k, v, p);
    if (!was.some(([, v]) => v) && !e.getAttribute('style')) e.removeAttribute('style');
  }
  covered.clear();
  if (!on) return 0;
  // the fields of a root and of every open shadow root in it, however deep
  const fields = (root) => [...root.querySelectorAll('input, textarea, select, [contenteditable]'),
    ...[...root.querySelectorAll('*')].filter((x) => x.shadowRoot).flatMap((x) => fields(x.shadowRoot))];
  for (const e of fields(document)) {
    if (!SW.refused(e)) continue;
    covered.set(e, COVER.map((k) => [k, e.style.getPropertyValue(k), e.style.getPropertyPriority(k)]));
    e.style.setProperty('-webkit-text-security', 'disc', 'important');
    e.style.setProperty('color', 'transparent', 'important');
    e.style.setProperty('-webkit-text-fill-color', 'transparent', 'important');
  }
  return covered.size;
};

// Whether the focus is in `el` (or in editable content inside it), where text may go.
SW.focusIn = (el) => {
  const a = SW.focus();
  return !!a && SW.within(a, el) && (a === el || a.isContentEditable);
};

// Puts text where the focus is, only if that is `el` and it may take text; the check and the
// insertion in one go, so nothing can move the focus in between.
SW.typeInto = (el, text) => {
  if (!SW.focusIn(el)) return { why: 'moved' };
  const why = SW.typeable(SW.focus());
  if (why) return { why };
  return { done: document.execCommand('insertText', false, text) };
};

const norm = (s) => String(s || '').replace(/\s+/g, ' ').trim();
const native = (el) => el.tagName === 'SELECT';
const optionsOf = (el) => (native(el) ? [...el.options] : [...el.querySelectorAll('[role=option]')]);
const labelOf = (o) => norm(o.tagName === 'OPTION' ? (o.label || o.text)
  : (o.getAttribute('aria-label') || o.innerText || o.textContent));
const off = (o) => o.disabled === true || o.getAttribute('aria-disabled') === 'true';
SW.labelIs = (o, label) => {
  const got = labelOf(o), want = norm(label);
  return got === want || got.toLowerCase() === want.toLowerCase();
};

// The option of `el` with that visible label (exact first, then any case), 'disabled' when it
// is turned off, or null.
SW.choice = (el, label) => {
  const opts = optionsOf(el);
  const want = norm(label);
  const o = opts.find((x) => labelOf(x) === want)
    || opts.find((x) => labelOf(x).toLowerCase() === want.toLowerCase());
  if (!o) return null;
  return off(o) ? 'disabled' : o;
};

SW.choices = (el) => {
  const names = optionsOf(el).map(labelOf);
  return { choices: names.slice(0, 30), more: Math.max(0, names.length - 30) };
};

// Sets a native select to `o`, only if `o` is still one of its options with that label and
// not turned off; input and change fired as a person's choice fires them.
SW.choose = (el, o, label) => {
  if (!native(el) || !optionsOf(el).includes(o) || !SW.labelIs(o, label) || off(o)) return false;
  el.selectedIndex = o.index;
  el.dispatchEvent(new Event('input', { bubbles: true }));
  el.dispatchEvent(new Event('change', { bubbles: true }));
  return true;
};

// The click guard. Armed with the element a click is meant for, it stops any trusted press or
// click that lands on something else (a cover slipped in on hover, the element moved away) and
// remembers what took it. It disarms itself after `ms`, so a step cut short by a dialog never
// leaves it standing in the person's way.
// A document that was open before Wilco came (`late`, told by Wilco) may have listeners of its
// own ahead of the guard, and is not armed. document.open() takes every listener away, the
// guard's too: a listener on a name nobody else knows answers for it before each arming.
{
  const g = { el: null, hit: null, until: 0 };
  // randomUUID needs a secure context; plain http pages have only getRandomValues
  const ping = `wilco-${crypto.getRandomValues(new Uint32Array(4)).join('-')}`;
  let heard = false;
  addEventListener(ping, () => { heard = true; }, true);
  const stop = (e) => {
    if (!g.el || !e.isTrusted || performance.now() > g.until) return;
    const t = e.composedPath()[0];
    if (t instanceof Node && SW.within(t, g.el)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    if (!g.hit) g.hit = t instanceof Element ? SW.name(t) : 'the page';
  };
  for (const type of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'auxclick', 'dblclick', 'contextmenu']) {
    addEventListener(type, stop, true);
  }
  // true, or why not: 'late', or 'gone' when the page took the guard away
  // whether the guard's listeners are still on the window
  SW.alive = () => {
    heard = false;
    dispatchEvent(new Event(ping));
    return heard;
  };
  SW.arm = (el, ms) => {
    if (late) return 'late';
    if (!SW.alive()) return 'gone';
    g.el = el; g.hit = null; g.until = performance.now() + ms;
    return true;
  };
  // what took the click, if anything, and whether the guard was still there to see it
  SW.disarm = () => {
    const hit = g.hit;
    g.el = null; g.hit = null;
    return { hit, alive: SW.alive() };
  };
}
