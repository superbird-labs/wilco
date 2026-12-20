// From superworkspace `packages/browser/sw_browser/dom.js` (github.com/madalintat/superworkspace),
// MIT, (c) superbird labs. Verbatim below this header. Wilco runs it only in its own isolated world
// ("wilco"), which the page's scripts can neither see nor replace.

// The in-page half of driving a browser.
//
// One round trip answers everything a gesture needs (is it there, where, is it
// covered, can a scroll reach it) instead of five that race the page. Everything
// works on the composed tree, through open shadow roots, so selection, hit
// testing and actionability never disagree about what the page is.

const SW = {
  // Every element matching, piercing open shadow roots.
  all(selector, root = document) {
    // Throws once on a bad selector. Swallowed per node, it read as "nothing
    // matches" and was retried for six seconds.
    document.querySelectorAll(selector);
    const found = [];
    const visit = (node) => {
      try { found.push(...node.querySelectorAll(selector)); } catch { /* a shadow root that refuses */ }
      for (const host of node.querySelectorAll('*')) if (host.shadowRoot) visit(host.shadowRoot);
    };
    visit(root);
    return found;
  },

  // Unquoted: whitespace-normalised, case-insensitive substring. Quoted: exact.
  // Deepest match wins: a wrapper containing the text is not the thing.
  byText(needle) {
    const exact = needle.length > 1 && needle[0] === '"' && needle.at(-1) === '"';
    const want = exact ? needle.slice(1, -1) : needle.trim().toLowerCase();
    const hits = [];
    for (const el of SW.all('*')) {
      if (el.tagName === 'SCRIPT' || el.tagName === 'STYLE') continue;
      const own = (el.textContent || '').slice(0, 4000);
      if (!own) continue;
      const got = exact ? own : own.replace(/\s+/g, ' ').trim().toLowerCase();
      if (exact ? got === want : got.includes(want)) hits.push(el);
    }
    return hits.filter((el) => !hits.some((other) => other !== el && el.contains(other)));
  },

  // Largest visible rect, then nearest the viewport's middle: a link wrapped
  // over two lines has two, and the middle of their union is between them.
  bestRect(el) {
    const rects = [...el.getClientRects()].filter((r) => r.width > 0 && r.height > 0);
    if (!rects.length) {
      const one = el.getBoundingClientRect();
      return one.width > 0 && one.height > 0 ? one : null;
    }
    const h = innerHeight, w = innerWidth;
    let best = null, bestScore = -Infinity;
    for (const r of rects) {
      const seen = Math.max(0, Math.min(r.bottom, h) - Math.max(r.top, 0))
                 * Math.max(0, Math.min(r.right, w) - Math.max(r.left, 0));
      const score = seen * 1e6 - Math.abs(r.top + r.height / 2 - h / 2);
      if (score > bestScore) { bestScore = score; best = r; }
    }
    return best;
  },

  // The part of the best rect inside the viewport, or null.
  visible(r) {
    const box = { left: Math.max(r.left, 0), right: Math.min(r.right, innerWidth),
                  top: Math.max(r.top, 0), bottom: Math.min(r.bottom, innerHeight) };
    return box.right <= box.left || box.bottom <= box.top ? null : box;
  },

  // The centre of the visible part, so a half-scrolled element is clicked where it is.
  point(el) {
    const r = SW.bestRect(el);
    if (!r) return null;
    const v = SW.visible(r);
    if (!v) return { x: r.left + r.width / 2, y: r.top + r.height / 2, offscreen: true };
    return { x: (v.left + v.right) / 2, y: (v.top + v.bottom) / 2, offscreen: false };
  },

  // How to bring it into view, as a request: the scroll is real wheel input
  // from outside, because a virtualised list ignores scrollIntoView. A clipping
  // pane hides it as surely as the viewport does (and the hit test then blames
  // whatever is behind the pane), so innermost clipper first, then the page.
  scrollRequest(el) {
    const r = SW.bestRect(el);
    if (!r) return null;
    let node = el.parentNode;
    while (node) {
      if (node instanceof ShadowRoot) { node = node.host; continue; }
      if (!(node instanceof Element) || node === document.documentElement || node === document.body) break;
      const box = node.getBoundingClientRect();
      const want = SW.gap(r, box.top, box.bottom, box.left, box.right, 20);
      if ((want.y || want.x) && SW.scrollable(node, want.x, want.y)) {
        // Wheel input goes where the pointer is: an offscreen pane comes into view first.
        if (SW.gap(box, 0, innerHeight, 0, innerWidth, 0).y) return SW.scrollRequest(node);
        return { x: box.left + box.width / 2, y: box.top + box.height / 2, deltaX: want.x, deltaY: want.y };
      }
      node = node.parentNode;
    }
    const want = SW.gap(r, 0, innerHeight, 0, innerWidth, 40);
    if (!want.y && !want.x) return null;
    return { x: innerWidth / 2, y: innerHeight / 2, deltaX: want.x, deltaY: want.y };
  },

  // How far past an edge a rect sits, plus a margin so it does not land flush.
  gap(r, top, bottom, left, right, margin) {
    return {
      y: r.top < top ? r.top - top - margin : (r.bottom > bottom ? r.bottom - bottom + margin : 0),
      x: r.left < left ? r.left - left - margin : (r.right > right ? r.right - right + margin : 0),
    };
  },

  // Scrollable towards the wanted direction, not already pinned at that edge.
  scrollable(el, wantX, wantY) {
    const style = getComputedStyle(el);
    const can = (overflow, pos, size, client, want) => want && /auto|scroll|overlay/.test(overflow)
      && size > client + 1 && (want < 0 ? pos > 0 : pos < size - client - 1);
    return can(style.overflowY, el.scrollTop, el.scrollHeight, el.clientHeight, wantY)
      || can(style.overflowX, el.scrollLeft, el.scrollWidth, el.clientWidth, wantX);
  },

  // A point a click would actually reach: centre first, then a fixed 5x5 grid
  // biased to the middle, the way a person clicks the uncovered strip of a card.
  reachable(el) {
    const r = SW.bestRect(el);
    const v = r && SW.visible(r);
    if (!v) return null;
    const along = [0.5, 0.25, 0.75, 0.1, 0.9];
    for (const fy of along) {
      for (const fx of along) {
        const x = v.left + (v.right - v.left) * fx, y = v.top + (v.bottom - v.top) * fy;
        const hit = SW.topAt(x, y);
        if (hit && (hit === el || el.contains(hit) || hit.contains(el))) return { x, y };
      }
    }
    return null;
  },

  // What is on top at a point, following shadow roots down.
  topAt(x, y) {
    let node = document.elementFromPoint(x, y);
    while (node && node.shadowRoot) {
      const inner = node.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === node) break;
      node = inner;
    }
    return node;
  },

  // Why it cannot be acted on, and where to act if it can, in one hit test.
  // `why` is a sentence because "the sticky header takes the click" is fixable
  // and "false" is not.
  check(el, pointer) {
    const no = (why) => ({ why, at: null });
    if (!el.isConnected) return no('the element is no longer in the page');
    if (el.closest('[hidden]')) return no('the element is inside a hidden container');
    if (el.closest('[inert]')) return no('the element is inside an inert container');
    const style = getComputedStyle(el);
    if (style.display === 'none') return no('the element has display: none');
    if (style.visibility === 'hidden') return no('the element has visibility: hidden');
    if (Number(style.opacity) === 0) return no('the element is fully transparent');
    if (!SW.bestRect(el)) return no('the element has no size on the page');
    if (SW.disabled(el)) return no('the element is disabled');
    const at = SW.point(el);
    if (!pointer) return { why: null, at };
    if (at.offscreen) {
      return SW.scrollRequest(el) ? { why: null, at }
        : no('the element is outside the page and nothing can scroll to it');
    }
    const hit = SW.reachable(el);
    if (hit) return { why: null, at: hit };
    // Covered and clipped-by-a-pane look identical to a hit test; only one is a problem.
    if (SW.scrollRequest(el)) return { why: null, at: null };
    const top = SW.topAt(at.x, at.y);
    return no(top && top !== el ? `${SW.name(top)} covers it and takes the click`
      : 'nothing on this element can be clicked');
  },

  disabled(el) {
    for (let node = el; node; node = node.parentElement) {
      if (node.disabled === true) return true;
      if (node.getAttribute && node.getAttribute('aria-disabled') === 'true') return true;
    }
    return false;
  },

  name(el) {
    const id = el.id ? `#${el.id}` : '';
    const cls = typeof el.className === 'string' && el.className
      ? `.${el.className.trim().split(/\s+/).slice(0, 2).join('.')}` : '';
    return `<${el.tagName.toLowerCase()}${id}${cls}>`;
  },

  // A verdict turned into an answer: ok, scroll, or error. `resolve` and `aim`
  // both end here, because when `aim` was split out of `resolve` it lost the
  // offscreen branch and clicked below-the-fold references at coordinates that
  // hit nothing, while reporting the element's name as though it had worked.
  answer(el, verdict, pointer, said) {
    const reach = () => SW.scrollRequest(el);
    if (verdict.why) {
      const scroll = pointer && reach();
      return scroll ? { scroll } : { error: said(verdict.why), blocked: verdict.why };
    }
    const at = verdict.at;
    if (!at || at.offscreen) {
      const scroll = reach();
      if (scroll) return { scroll };
      if (pointer) return { error: said('nothing on it can be clicked') };
    }
    return { ok: true, x: at ? at.x : 0, y: at ? at.y : 0, name: SW.name(el) };
  },

  // Find by selector or `text=`, never first-match-wins.
  resolve(selector, pointer) {
    let candidates;
    try {
      candidates = selector.startsWith('text=') ? SW.byText(selector.slice(5)) : SW.all(selector);
    } catch (bad) {
      return { error: `${selector} is not a selector this page understands` };
    }
    if (!candidates.length) return { missing: true, error: `nothing matches ${selector}` };
    const checked = candidates.map((el) => [el, SW.check(el, pointer)]);
    const open = checked.filter(([, verdict]) => verdict.why === null);
    if (open.length > 1) {
      const names = open.slice(0, 5).map(([el]) => SW.name(el));
      return { ambiguous: names,
               error: `${selector} matches ${open.length} things that could all be used: ${names.join(', ')}` };
    }
    const [el, verdict] = open[0] || checked[0];
    return SW.answer(el, verdict, pointer, (why) => `${selector} is there and cannot be used: ${why}`);
  },

  // Where to click an element a snapshot reference already chose.
  aim(el) {
    if (!el || !el.isConnected) return { error: 'it is no longer in the page' };
    if (!(el instanceof Element)) return { error: 'that is part of the page rather than something on it' };
    return SW.answer(el, SW.check(el, true), true, (why) => why);
  },

  rows(els, fields) {
    return els.map((el) => Object.fromEntries(fields.map((f) => [f, SW.field(el, f)])))
      .filter((row) => Object.values(row).some((v) => v !== null && v !== ''));
  },

  // Called once per scroll step and merged outside: a virtualised list read
  // once after scrolling has lost everything above the viewport.
  harvest(selector, fields) { return SW.rows(SW.all(selector), fields); },

  // The rows of a list, or none if `el` is itself a row. Children stand in only
  // for a list-like container: an <li> of two spans is one row, not two.
  itemsOf(el) {
    const ITEM = 'article,li,tr,[role=article],[role=listitem],[role=row],[role=option],[role=treeitem]';
    if (el.matches(ITEM)) return [];
    const nested = (n) => {
      const up = n.parentElement && n.parentElement.closest(ITEM);
      return up && up !== el && el.contains(up);
    };
    const found = SW.all(ITEM, el).filter((n) => n !== el && !nested(n));
    if (found.length) return found;
    const LIST = 'ul,ol,table,tbody,[role=list],[role=feed],[role=grid],[role=listbox],[role=tree],[role=menu],[role=table],[role=rowgroup]';
    return el.matches(LIST) ? Array.from(el.children) : [];
  },

  // A list gives its items, anything else itself, so `@12` means the same to
  // read and collect whether it named a timeline or one post in it.
  harvestFrom(el, fields) {
    if (!el || !(el instanceof Element)) return [];
    const items = SW.itemsOf(el);
    return SW.rows(items.length ? items : [el], fields);
  },

  // Links from the nearest link, times from <time>, else a data- attribute.
  field(el, field) {
    if (field === 'permalink' || field === 'href' || field === 'url') {
      const link = el.tagName === 'A' ? el : el.querySelector('a[href]') || el.closest('a[href]');
      return link ? link.href : null;
    }
    // Every link in the row, in order: on a search result the first link is the author's and
    // the post's own address is one further in, so one `permalink` cannot say which is which.
    if (field === 'links') return Array.from(el.querySelectorAll('a[href]')).slice(0, 30).map((a) => a.href);
    if (field === 'text' || field === 'body') return SW.text(el);
    if (field === 'posted_at' || field === 'at') {
      const time = el.querySelector('time[datetime]') || el.closest('time[datetime]');
      return time ? time.getAttribute('datetime') : null;
    }
    const attr = el.getAttribute && el.getAttribute(`data-${field}`);
    if (attr !== null && attr !== undefined) return attr;
    const inner = el.querySelector(`[data-${field}]`);
    if (inner) return inner.getAttribute(`data-${field}`) || SW.text(inner);
    return null;
  },

  text(el) { return (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 4000); },

  // Where the page is, so a scroll that changed nothing is noticed.
  where() {
    return { y: Math.round(scrollY), height: Math.round(document.documentElement.scrollHeight) };
  },
};

// `return`, not a bare `SW;`: this is evaluated inside a function wrapper, where
// a completion value is not a return value and `window.__sw` would be undefined.
return SW;
