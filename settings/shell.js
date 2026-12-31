/* Settings page (its scripts share one scope: see base.js): the nav (PAGES, SECTIONS), the pages, loading and boot. Loads last: it sets window.settingsHost, Rondell's way into the page, once every script has loaded, then initShell() starts the page. */
'use strict';

const PAGES = [
  { id: 'rings', label: 'Rings', icon: 'ring', render: renderRings },
  { id: 'models', label: 'Models', icon: 'key', render: renderModels },
  { id: 'shortcuts', label: 'Shortcuts', icon: 'key-command', render: renderShortcuts },
  { id: 'settings', label: 'Settings', icon: 'settings', render: renderSettings },
];
/* The Settings page's sections: each is a page of its own, listed under Settings in the nav (icon = the nav row's) */
const SECTIONS = [
  { id: 'answer', label: 'Chat panel', icon: 'panel' },
  { id: 'notes', label: 'Notes', icon: 'notes' },
  { id: 'theme', label: 'Theme', icon: 'eye' },
  { id: 'files', label: 'File search', icon: 'search' },
  { id: 'media', label: 'Media', icon: 'music' },
  { id: 'system', label: 'System', icon: 'power' },
  { id: 'backup', label: 'Backup', icon: 'download' },
  { id: 'about', label: 'About', icon: 'list' },
];
const sectionOf = () => SECTIONS.find(x => x.id === S.section) || SECTIONS[0];
/* Page ids from before: General was 'panel' (and Jev's page before it) */
const OLD_PAGES = { general: 'settings', panel: 'settings', jev: 'settings', media: 'settings', hotkeys: 'shortcuts' };
let loadTimer = 0;

/* The left side: the list (on Rings its rings, in the order Rondell checks them; on Settings its sections), the only part
   that scrolls, and the pages pinned under it; Rings has a row only away from Rings, the list being that page */
const navList = h('div.nav-list'), navPin = h('div.nav-pin');
/* Only when what it shows changed: a rebuild under a press (a field committing on blur) would swallow the click */
let navShown = '', navCur = '';
function paintNav() {
  if (!els.nav) return;
  const rings = S.ready && S.page === 'rings', rtree = rings ? ringTree() : null, cur = rings ? (curRing() || {}).id || '' : '';
  if (rtree) keepShownOpen(rtree, curRing());
  const shows = JSON.stringify([S.page, rings ? [rtree.map(({ g, depth }) => [g.id, g.name, depth, !!g.off]), [...navFolded]] : S.page === 'settings' && sectionOf().id]);
  if (shows === navShown) {
    // another ring of the same tree: only its row's state changes and the highlight glides (a rebuild repaints the nav)
    if (cur === navCur) return;
    navCur = cur;
    for (const b of els.nav.querySelectorAll('.nav-ring[data-key^="ring:"]')) {
      const on = b.dataset.key === 'ring:' + cur;
      b.classList.toggle('on', on);
      if (on) b.setAttribute('aria-current', 'true'); else b.removeAttribute('aria-current');
    }
    placeNavInd();
    return;
  }
  const was = navShown ? JSON.parse(navShown) : null;
  navShown = shows; navCur = cur;
  const a = document.activeElement, had = a && els.nav.contains(a) ? a.dataset.key : '';
  setKids(navList, rings ? navRings(rtree) : S.page === 'settings' ? navSections() : null);
  setKids(navPin, PAGES.filter(pg => pg.id !== 'rings' || S.page !== 'rings').map(pg =>
    h('button.nav-b', { type: 'button', 'data-key': 'page:' + pg.id, 'aria-current': S.page === pg.id ? 'page' : null, onclick: () => pg.id === 'settings' ? openSection(SECTIONS[0].id) : go(pg.id) }, pg.icon === 'ring' ? ico('ring', 14) : h('span.i', libIcon(pg.icon, 14)), pg.label)));
  // (the Rings row goes on arriving at Rings: focus lands on the shown ring)
  if (had) { const key = `#nav [data-key="${CSS.escape(had)}"]`; refocus($(key) ? key : '#nav .nav-ring.on, #nav .nav-b[aria-current], #nav .nav-new'); }
  // arriving at a page, its row in the list is in view
  if (!was || was[0] !== S.page) { const on = $('.nav-ring.on', navList); if (on) on.scrollIntoView({ block: 'nearest' }); }
  // The rings grow into the list, as do the sections
  const tree = $('.nav-rings', els.nav);
  if (tree && was && (was[0] !== S.page || !was[1])) {
    const hgt = tree.offsetHeight, a = anim(tree, [{ height: 0, opacity: 0 }, { height: hgt + 'px', opacity: 1 }], { duration: 430, easing: easing('--spring-flat') });
    if (a) { tree.style.overflow = 'hidden'; a.finished.then(() => { tree.style.overflow = ''; }, () => {}); }
  }
  placeNavInd();
}
/* One highlight slides to where you are: the open pill, else the shown ring, else the page. It's kept across the nav's
   rebuilds, so it glides from the row it was on. It lives in the nav, over both the list and the pinned rows, so a row in
   the list is placed by the list's scroll and cut at its edges (a row scrolled out shows none). now: no glide (it follows a
   scroll or a resize). */
const navInd = h('span.nav-ind', { 'aria-hidden': 'true' });
function placeNavInd(now = false) {
  const nav = els.nav, cur = $('.nav-ring.on', nav) || $('.nav-b[aria-current="page"]', nav);
  nav.querySelectorAll('.is-ind').forEach(e => e.classList.remove('is-ind'));
  if (!cur || !cur.offsetWidth) { nav.classList.remove('has-ind'); return; }
  cur.classList.add('is-ind');
  const first = now || !nav.classList.contains('has-ind') || !!navInd.style.clipPath;   // (from a row scrolled out, no flight across the pane)
  if (first) navInd.style.transition = 'none';
  // its place in the nav, not counting transforms (a row that's still fading in)
  let x = 0, y = 0;
  for (let e = cur; e && e !== nav; e = e.offsetParent) {
    x += e.offsetLeft; y += e.offsetTop;
    if (e.offsetParent && e.offsetParent !== nav) { x += e.offsetParent.clientLeft; y += e.offsetParent.clientTop; }
  }
  let cutT = 0, cutB = 0;
  if (navList.contains(cur)) {
    y -= navList.scrollTop;
    cutT = Math.max(0, navList.offsetTop - y);
    cutB = Math.max(0, y + cur.offsetHeight - navList.offsetTop - navList.clientHeight);
  }
  Object.assign(navInd.style, { width: cur.offsetWidth + 'px', height: cur.offsetHeight + 'px', transform: `translate(${x}px, ${y}px)`,
    clipPath: cutT || cutB ? `inset(${cutT}px 0 ${cutB}px)` : '' });
  nav.classList.add('has-ind');
  if (first) { void navInd.offsetWidth; navInd.style.transition = ''; }
}
/* Rings folded shut in the nav (this window only): their sub rings are hidden. The shown ring's parents never are */
const navFolded = new Set();
const keepShownOpen = (tree, cur) => {
  const at = tree.findIndex(t => t.g === cur);
  for (let i = at, d = at < 0 ? 0 : tree[at].depth; i >= 0 && d > 0; i--) if (tree[i].depth < d) { navFolded.delete(tree[i].g.id); d = tree[i].depth; }
};
/* Folding the shown ring's parent goes to that parent */
function foldRing(g, shut) {
  const tree = ringTree(), at = tree.findIndex(t => t.g === g), cur = curRing();
  if (!shut) navFolded.delete(g.id);
  else {
    navFolded.add(g.id);
    const end = tree.findIndex((t, i) => i > at && t.depth <= tree[at].depth);
    if (tree.slice(at + 1, end < 0 ? tree.length : end).some(t => t.g === cur)) { openRing(g.id); return; }
  }
  paintNav();
}
/* Dragging a ring with rules up or down the nav orders it: the nav's order is the order its rules are checked in, so a drop
   is the trigger pane's Order Earlier / Later pressed until it's there (navMoveTo, one Undo). A line marks the gap; past the
   nav's right edge the press goes on as navDrag's drag onto the ring (dragBegin), the order untouched. While it moves only
   the line's transform and opacity change, from one rAF loop that stops when still (P2). */
const navDropLine = h('span.nav-drop', { 'aria-hidden': 'true' });
// each ring with rules (the list's first top rows, in rule order) as its block of rows (its sub rings too), in list content px
function navBlocks() {
  const nav = navList, nr = nav.getBoundingClientRect(), x0 = nr.left + nav.clientLeft, y0 = nr.top + nav.clientTop - nav.scrollTop, tree = ringTree(), out = [];
  tree.forEach(({ g, depth }, i) => {
    if (depth || !rulesFor(g.id).length) return;
    const b = { g, a: Infinity, b: -Infinity, x: 0, w: 0 };
    for (let j = i; j < tree.length && (j === i || tree[j].depth); j++) {
      const el = $(`.nav-ring[data-key="ring:${CSS.escape(tree[j].g.id)}"]`, nav);   // (a folded one isn't there)
      if (!el) continue;
      const r = el.getBoundingClientRect();
      b.a = Math.min(b.a, r.top - y0); b.b = Math.max(b.b, r.bottom - y0);
      if (j === i) { b.x = r.left - x0; b.w = r.width; }
    }
    out.push(b);
  });
  return out;
}
function navReorder(row, g) {
  row.addEventListener('pointerdown', e => {
    if (e.button !== 0 || !e.isPrimary || D) return;
    if (gesture) gesture();   // (a press whose release was never seen)
    const nav = navList, line = navDropLine, x0 = e.clientX, y0 = e.clientY, pid = e.pointerId, glide = !calm() && !still();
    let on = false, dead = false, blocks = [], reach = [], from = -1, k = -1, px = x0, py = y0, ly = 0, shown = false, raf = 0, last = 0;
    // the place it would drop to: the one Order's steps can reach nearest the gap under the pointer; -1 off the nav or its own
    const aim = () => {
      const r = nav.getBoundingClientRect();
      if (px > r.right) return -1;
      const y = py - r.top - nav.clientTop + nav.scrollTop, n = blocks.filter(b => (b.a + b.b) / 2 < y).length, t = n > from ? n - 1 : n;
      const q = reach.reduce((a, x) => (Math.abs(x - t) <= Math.abs(a - t) ? x : a), from);   // (a tie goes away from its own place)
      return q === from ? -1 : q;
    };
    // that place's gap (0 above the first ring … n below the last)
    const gapY = q => { const n = q > from ? q + 1 : q; return n === 0 ? blocks[0].a - 1 : n === blocks.length ? blocks[n - 1].b + 1 : (blocks[n - 1].b + blocks[n].a) / 2; };
    const frame = now => {
      raf = 0;
      const dt = last ? Math.min(.05, (now - last) / 1000) : 1 / 60, r = nav.getBoundingClientRect(), s0 = nav.scrollTop;
      last = now;
      // held near the nav's top or bottom edge it scrolls, if it can
      const v = py < r.top + 28 ? -1 : py > r.bottom - 28 ? 1 : 0;
      if (v && px <= r.right) { nav.scrollTop += v * 8; if (nav.scrollTop !== s0) k = aim(); }
      if (k >= 0) {
        const ty = gapY(k);
        ly = glide && shown ? ly + (ty - ly) * Math.min(1, dt * 24) : ty;
        if (Math.abs(ty - ly) < .5) ly = ty;
        line.style.transform = `translateY(${(ly - 1).toFixed(1)}px)`;
      }
      if (shown !== k >= 0) { shown = k >= 0; line.style.opacity = shown ? '1' : '0'; }
      if ((k >= 0 && ly !== gapY(k)) || nav.scrollTop !== s0) raf = requestAnimationFrame(frame);
      else last = 0;
    };
    const kick = () => { if (!raf) raf = requestAnimationFrame(frame); };
    const begin = () => {
      on = true; blocks = navBlocks(); from = blocks.findIndex(b => b.g.id === g.id); reach = navReach(g.id);
      Object.assign(line.style, { left: blocks[0].x + 2 + 'px', width: Math.max(0, blocks[0].w - 10) + 'px', opacity: '0', transform: '' });
      nav.append(line);
      row.classList.add('lifted');
      document.documentElement.classList.add('rdrag');
      try { row.setPointerCapture(pid); } catch (x) { /* already gone */ }
      window.addEventListener('keydown', key, true);
    };
    // the drag's marks go (an Escape cancel keeps watching the press, so its release isn't a click)
    const clear = () => {
      dead = true;
      cancelAnimationFrame(raf); raf = 0;
      line.remove(); row.classList.remove('lifted');
      document.documentElement.classList.remove('rdrag');
      window.removeEventListener('keydown', key, true);
    };
    const key = ev => { if (ev.key === 'Escape') { ev.preventDefault(); ev.stopPropagation(); clear(); } };
    const move = ev => {
      if (ev.pointerId !== pid) return;
      if (!(ev.buttons & 1)) { stop(); return; }   // let go where the page couldn't see
      // (the ring as it is now: an Undo swaps the rings for new objects and the row may outlive that)
      const rg = row.isConnected && ringById(g.id);
      if (!on) {
        if (Math.hypot(ev.clientX - x0, ev.clientY - y0) < DRAG.start) return;
        if (!rg) { off(); return; }
        // (one that lost its rules since the row was built only goes onto the ring)
        if (!rulesFor(rg.id).length) { off(); const w = navDrag(rg); if (w) dragBegin(row, w, ev); return; }
        begin();
      }
      if (dead) return;
      if (!rg) { stop(); return; }   // (a rebuild replaced it)
      px = ev.clientX; py = ev.clientY;
      // past the nav, over the page: the drag onto the ring takes the press over (not while a pill or Replace is open)
      const w = px > nav.getBoundingClientRect().right && navDrag(rg);
      if (w) { stop(); dragBegin(row, w, ev); return; }
      k = aim(); kick();
    };
    const up = ev => {
      if (ev.pointerId !== pid) return;
      if (on) {
        const eat = c => { c.stopPropagation(); c.preventDefault(); };   // the click that follows a drag isn't one
        window.addEventListener('click', eat, true);
        setTimeout(() => window.removeEventListener('click', eat, true), 80);
      }
      if (on && !dead && ev.type === 'pointerup') { px = ev.clientX; py = ev.clientY; k = aim(); } else k = -1;
      const to = k;
      stop();
      if (to >= 0) navMoveTo(g.id, to);
    };
    const lost = ev => { if (ev.pointerId === undefined || ev.pointerId === pid) stop(); };
    const ls = [['pointermove', move, window], ['pointerup', up, window], ['pointercancel', up, window], ['blur', lost, window], ['lostpointercapture', lost, row]];
    const off = () => { for (const [t, f, o] of ls) o.removeEventListener(t, f); if (gesture === off) gesture = null; };
    const stop = () => { off(); if (on && !dead) clear(); };
    gesture = off;
    for (const [t, f, o] of ls) o.addEventListener(t, f);
  });
}
/* A ring with rules to place `to` among them: Order's Earlier or Later pressed that many times, one Undo */
function navMoveTo(id, to) {
  const at = () => S.settings.rings.findIndex(r => r.id === id);
  let i = at();
  const d = to < i ? -1 : 1;
  if (i < 0 || to === i) return;
  undoBreak();
  while ((to - i) * d > 0 && ringCanMove(ringById(id), d)) {
    ringMove(ringById(id), d);
    const j = at();
    if (j === i || j < 0) break;   // (no step made: never loop on)
    i = j;
  }
}
/* The places Order's steps can take ring `id` to among the rings with rules (ringMove's steps on a copy of the rules: one
   whose rules sit between another's is passed whole, so not every gap is a place) */
function navReach(id) {
  const order = rules => [...new Set(rules.map(r => r.ring))], out = [order(S.settings.rules).indexOf(id)];
  for (const d of [-1, 1]) {
    for (let rules = S.settings.rules; ;) {
      const ids = order(rules), i = ids.indexOf(id);
      if (i < 0 || i + d < 0 || i + d >= ids.length) break;
      const theirs = rules.filter(r => r.ring === ids[i + d]), next = rules.filter(r => r.ring !== id);
      next.splice(d < 0 ? next.indexOf(theirs[0]) : next.indexOf(theirs[theirs.length - 1]) + 1, 0, ...rules.filter(r => r.ring === id));
      rules = next;
      out.push(order(rules).indexOf(id));
    }
  }
  return out;
}
/* Alt+Up / Down on a ring with rules moves it one place, as Order does, and says where it is now */
function navMoveKey(e, g) {
  const d = { ArrowUp: -1, ArrowDown: 1 }[e.key], rg = ringById(g.id);   // (the ring as it is now, as navReorder)
  if (!d || !e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || !rg || !rulesFor(rg.id).length) return;
  e.preventDefault();
  if (ringCanMove(rg, d)) { undoBreak(); ringMove(rg, d); }
  refocus(`#nav .nav-ring[data-key="ring:${CSS.escape(rg.id)}"]`);   // (the rebuild puts it back; this if it couldn't)
  const ruled = S.settings.rings.filter(r => rulesFor(r.id).length);
  say(`${rg.name || 'Untitled ring'}, ${ruled.findIndex(r => r.id === rg.id) + 1} of ${ruled.length}`);
}
function navRings(tree) {
  const cur = curRing();
  let below = Infinity;   // rows deeper than this are folded away
  return h('div.nav-rings', { role: 'group', 'aria-label': 'Rings' },
    tree.map(({ g, depth }, i) => {
      if (depth > below) return null;
      const kids = (tree[i + 1] || { depth: 0 }).depth > depth, shut = kids && navFolded.has(g.id), on = !!cur && g.id === cur.id;
      below = shut ? depth : Infinity;
      // a parent folds by its chevron (its row's key, so a rebuild puts focus back on the row), or Left / Right on its row
      const row = h('button.nav-ring' + (depth ? '.sub' : '') + (on ? '.on' : ''), { type: 'button', 'data-key': 'ring:' + g.id, 'aria-current': on ? 'true' : null,
        'aria-expanded': kids ? String(!shut) : null, style: depth ? `padding-left:${10 + depth * 14}px` : null, onclick: () => openRing(g.id),
        onkeydown: e => { if (kids && e.key === (shut ? 'ArrowRight' : 'ArrowLeft')) { e.preventDefault(); foldRing(g, !shut); } else if (!depth) navMoveKey(e, g); },
        oncontextmenu: e => ringNavMenu(e, g) },
        h('span.nl', g.name || 'Untitled ring'), g.off ? h('span.ring-off', 'Off') : null);
      // a ring with rules moves up or down the nav (its rules' order) and hands off onto the ring past the nav; the others
      // only go onto the ring (a sub ring, a copy or a link; not a row a rebuild replaced under the press)
      if (!depth && rulesFor(g.id).length) navReorder(row, g);
      else pointerDrag(row, () => (row.isConnected ? navDrag(g) : null));
      return kids ? h('div.nav-par', row, h('button.nav-fold' + (shut ? '.shut' : ''), { type: 'button', tabindex: -1, 'data-key': 'ring:' + g.id, 'aria-hidden': 'true',
        title: shut ? 'Show sub rings' : 'Hide sub rings', onclick: () => foldRing(g, !shut) }, ico('chevdown', 12))) : row;
    }),
    // (leaving the ring asks first; the new ring is saved as it's made)
    h('div.nav-end'),
    h('button.btn.ghost.sm.nav-new', { type: 'button', 'data-key': 'new', 'aria-label': 'New ring', onclick: () => askLeave('ring', () => newRingDialog({ onCreate: g => { keepPlaces(); openRing(g.id); } })) }, ico('plus', 13), 'New ring'));
}
/* Right-click a ring in the nav (or its menu key): Edit ring's own actions (renameRing, duplicateRing, deleteRing). A ring
   that isn't shown is shown first (asking about the shown one's changes, as its click does), so each is held or saved
   exactly as Edit ring's is on that ring */
function ringNavMenu(e, g) {
  e.preventDefault();
  const on = go => (g === curRing() ? go(g) : askLeave(ringLeave(g), () => { showRing(g.id); const r = ringById(g.id); if (r) go(r); }));
  // into the shown ring as a sub ring, as the Ring card's list adds one (not while a pill or Replace is open)
  const cur = curRing(), into = !S.pillId && !S.shelf && cur, tip = cur ? `Into ${trunc(cur.name || 'Untitled ring', 24)}` : null;
  const named = !!String(g.name || '').trim();   // --ring / a link name a ring by its name only
  menu(e.currentTarget, [
    { label: 'Edit', icon: 'pen', onClick: () => askLeave(ringLeave(g), () => { S.pane = 'edit'; showRing(g.id); }) },
    { label: 'Rename', icon: 'type', onClick: () => on(navRename) },
    { label: 'Duplicate', icon: 'dup', onClick: () => on(duplicateRing) },
    '-',
    into && { label: 'Copy as sub ring', icon: 'dup', sub: tip, onClick: () => addFromRecipe(subRecipe(g, false, copyName(g)), cur, Infinity) },
    into && canLink(g, cur) && { label: 'Link as sub ring', icon: 'link', sub: tip, onClick: () => addFromRecipe(subRecipe(g, true), cur, Infinity) },
    named && { label: 'Copy command', icon: 'copy', onClick: () => copyLaunch('ring', g.name) },
    named && { label: 'Copy link', icon: 'link', onClick: () => copyLaunch('link', g.name) },
    { label: 'Copy as text', icon: 'copy', onClick: () => copyRingText(g) },
    '-',
    { label: 'Delete', icon: 'trash', danger: true, onClick: () => on(deleteRing) },
  ]);
}
/* Rename in place: a field in the row's place; Enter or leaving it renames as Edit ring's Name does (touch repaints the
   nav), Escape or an unchanged or empty name puts the row back (no rebuild: a click on another row still lands) */
function navRename(g) {
  const row = $(`#nav .nav-ring[data-key="ring:${CSS.escape(g.id)}"]`), t = ringTree().find(x => x.g === g);
  if (!row) return;
  const inp = h('input.input.nav-rename', { type: 'text', maxlength: '28', value: g.name, autocomplete: 'off', 'aria-label': 'Ring name' });
  inp.style.marginLeft = (2 + (t ? t.depth : 0) * 14) + 'px';
  let done = false;
  const end = (keep, key) => {
    if (done) return;
    done = true;
    const v = inp.value.trim();
    if (keep && v && v !== g.name) { renameRing(g, v); touch(); paintRings(); }
    else inp.replaceWith(row);
    if (key) refocus(`#nav [data-key="ring:${CSS.escape(g.id)}"]`);
  };
  inp.addEventListener('keydown', e => {
    if (e.key === 'Enter') { e.preventDefault(); end(true, true); }
    else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); end(false, true); }
  });
  inp.addEventListener('blur', () => end(true));
  row.replaceWith(inp);
  inp.focus(); inp.select();
}
/* A section of Settings in the nav: built as the rings are */
function navSections() {
  return h('div.nav-rings.nav-secs', { role: 'group', 'aria-label': 'Settings' },
    SECTIONS.map(x => {
      const on = x.id === sectionOf().id;
      return h('button.nav-ring' + (on ? '.on' : ''), { type: 'button', 'data-key': 'sec:' + x.id, 'aria-current': on ? 'true' : null,
        onclick: () => openSection(x.id) }, h('span.nl', x.label));
    }));
}
/* Where the shown page sits in the nav, so a new one comes from the side you moved toward */
const navPos = () => PAGES.findIndex(p => p.id === S.page) * 100 + (S.page === 'rings' && S.ready ? ringTree().findIndex(t => t.g === curRing()) + 1 : S.page === 'settings' ? SECTIONS.indexOf(sectionOf()) + 1 : 0);
/* Leaving a ring or a pill's editor with changes asks first (askLeave) */
function openSection(id) {
  if (S.page === 'settings' && S.section === id && S.ready) return;
  askLeave('ring', () => showSection(id));
}
function showSection(id) {
  closePopup(false);
  const was = navPos();
  S.pillId = '';
  editorHooks = {};
  S.page = 'settings'; S.section = id;
  renderPage(0, Math.sign(navPos() - was));
}
/* A ring's own sub ring and back (its folder pill, the From row, the nav) is one way through, so it doesn't ask: the
   edits are kept (syncPlaces), as a pill added in the parent and its new ring belong together */
const ringKin = (a, b) => { for (let g = a, n = 0; g && n < 10; g = parentRing(g), n++) if (g === b) return true; return false; };
// what leaving for ring `to` asks about: the open pill only (the same ring, or its kin), else the ring
const ringLeave = to => {
  const cur = S.page === 'rings' && curRing();
  return cur && to && (cur === to || ringKin(to, cur) || ringKin(cur, to)) ? 'pill' : 'ring';
};
function openRing(id) { askLeave(ringLeave(ringById(id)), () => showRing(id)); }
/* A pill that opens the shown ring (its From row), in its own ring: by the same rule */
function openOpener(p) { askLeave(ringLeave(ringOfPill(p.id)), () => openPill(p.id)); }
function showRing(id) {
  closePopup(false);
  const was = navPos();
  if (S.page !== 'rings') go('rings');
  // from a ring to another the page stays: only what shows the ring repaints, the pane kept (a page rebuild and its
  // entrance repainted the whole window)
  const keep = S.page === 'rings' && !S.pillId && ringsHost && ringsHost.isConnected ? (S.when || S.shelf ? '' : S.pane) : null;
  S.ringId = id; S.pillId = ''; S.replaceId = ''; S.shelf = false; S.addTap = false; S.when = false;   // (Replace, the quick tap's shelf and the trigger's pane belong to the ring they were opened on)
  editorHooks = {};
  if (keep != null) paintRings(keep);
  else renderPage(0, Math.sign(navPos() - was));
}
function go(id) {
  if (id === S.page && S.ready) { if (S.pillId) closePillToRing(); return; }
  askLeave('ring', () => showPage(id));
}
function showPage(id) {
  closePopup(false);
  const was = navPos();
  S.pillId = ''; S.replaceId = ''; S.shelf = false; S.addTap = false; S.when = false;
  editorHooks = {};
  scRings = []; scListed = [];   // (the Shortcuts page's rings and pills picked on a visit stay listed only for that visit)
  S.page = id;
  paintNav();
  renderPage(0, Math.sign(navPos() - was));
}
/* from: 1 or -1, the page comes in from below or above (a move down or up the nav); else it fades in */
const pageScroll = () => ($('.canvas', els.view) || els.view).scrollTop;
function renderPage(scroll = 0, from = 0) {
  if (ringRO) ringRO.disconnect();
  ringFit = ringsHost = whenHost = pillHost = shelfHost = stageWas = null;
  tryPaint = previewPaint = pillColorPaint = null;
  if (!S.ready) { renderLoading(); return; }
  paintCalm();
  applyAppearance();   // (S.settings replaced: a reset, an import, Undo)
  syncPlaces();   // (the Rings page syncs again as it paints)
  const page = h(from ? 'div.page' : 'div.page.fade-in');
  setKids(els.view, page);
  const pg = PAGES.find(p => p.id === S.page);
  pg.render(page);
  paintNav();
  const canvas = $('.canvas', page);
  if (canvas) canvas.scrollTop = scroll;
  if (from) anim(page, [{ opacity: 0, transform: `translateY(${from * 10}px)` }, { opacity: 1, transform: 'none' }], { duration: 220, easing: easing('--ease-out') });
}
function renderLoading() {
  if (S.loadError) {
    setKids(els.view, h('div.state-box', { role: 'alert' }, h('h2', { style: 'font:600 18px var(--font-d);color:var(--t1)' }, "Couldn't load your settings"),
      h('p.load-err', S.loadError), h('p', 'Nothing was changed. Fix or move the file, then try again.'),
      h('button.btn.primary', { type: 'button', onclick: boot }, 'Try again')));
    return;
  }
  setKids(els.view, h('div.state-box', { role: 'status' }, h('div.spinner'), h('p', 'Loading your settings…')),
    h('div.skeleton', { style: 'height:120px;margin-top:8px' }));
}
function resetDefaults() {
  if (!S.ready) return;   // nothing loaded (an unreadable file): nothing to reset
  confirmDialog({
    at: document.activeElement, title: 'Reset to defaults?', okLabel: 'Reset everything', danger: true,
    text: 'All your rings, rules, models, hotkeys and panel choices go back to how Rondell came. Your API keys stay as they are.',
    onOk: () => {
      const keep = S.settings.providers, named = S.settings.apiKeys;
      const d = normalize(clone(S.defaults || FALLBACK_DEFAULTS));
      d.providers = keep; d.apiKeys = named;
      d.onboarded = S.settings.onboarded;   // a reset doesn't bring the welcome window back
      S.settings = d;
      S.ringId = ''; S.pillId = '';
      S.modelLists = {};
      touch();
      renderPage();
      toast({ text: 'Everything is back to the defaults.', ms: 4000 });
    },
  });
}

/* The answer panel's pin and the tray's Start with Windows write the file while Settings is open: every section that changed
   there is taken, unless this page changed it too (its edit is saved over it, as before) */
function takeOutside(src) {
  const keep = S.migrated, inc = normalize(clone(src)), changed = [];
  S.migrated = keep;
  for (const k of Object.keys(inc)) {
    if (k === 'providers' || k === 'apiKeys' || k === 'version') continue;
    const c = canon(inc[k]);
    if (c === synced[k]) continue;
    if (canon(S.settings[k]) !== synced[k]) continue;
    S.settings[k] = inc[k]; synced[k] = c; changed.push(k);
  }
  // (a library pill's editor on Shortcuts, as the Rings page: only what it shows repaints it, else its field loses the caret)
  const onLib = S.page === 'shortcuts' && !!S.pillId, onRings = S.page === 'rings' || onLib;
  if (changed.some(k => !onRings || ['rings', 'rules', 'models', 'ringLook', 'theme', 'pillColors'].includes(k) || (onLib && k === 'library'))) renderPage(pageScroll());
}

function onLoaded(m) {
  clearTimeout(loadTimer);
  if (S.ready) {   // silent refresh after the host encrypted a pasted key
    const src = (m.settings || {}).providers || {};
    for (const k of KEY_PROVS) {
      const mine = S.settings.providers[k];
      if (src[k] && mine.keySource === 'paste' && !S.keyPending[k]) { mine.key = src[k].key || ''; if (provRepaint[k]) provRepaint[k](); }
    }
    if (m.settings) takeOutside(m.settings);
    forgetPosted();   // the file changed outside the page: the next save goes out whatever it holds
    return;
  }
  // an unreadable settings file is not a first run: say so, and don't save the defaults over it
  if (m.error) { S.loadError = String(m.error); renderLoading(); return; }
  S.loadError = '';
  S.defaults = m.defaults || clone(FALLBACK_DEFAULTS);
  S.env = Array.isArray(m.env) ? m.env : [];
  S.winLangs = Array.isArray(m.languages) ? m.languages : [];
  S.monitors = Array.isArray(m.monitors) ? m.monitors : [];
  S.keyLabels = m.keyLabels && typeof m.keyLabels === 'object' ? m.keyLabels : {};
  S.icons = m.icons || {};
  S.version = m.version || '';
  S.name = m.name || 'Rondell';
  if (m.light && !S.light) fitLight();
  S.rustyfiles = m.rustyfiles === true;   // the copy of RustyFiles' store: Theme has its switch
  S.userIcons = Array.isArray(m.userIcons) ? m.userIcons.filter(u => u && /^file:/.test(u.icon) && u.url) : [];
  S.settings = normalize(m.settings ? m.settings : clone(S.defaults));
  applyAppearance();
  S.ready = true;
  syncSections(S.settings);
  undoReset();
  if (S.migrated) touch(); else syncPosted();   // (a migration reaches the file with this save)
  deepLink();
  // a right click on a pill in the ring opens Settings at that pill; the Find files bar's Open Settings while file
  // search is off, at the File search card
  if (m.focus && ringOfPill(m.focus)) { S.page = 'rings'; S.ringId = ringOfPill(m.focus).id; S.pillId = m.focus; }
  if (m.focus === FILES_FOCUS) { S.page = 'settings'; S.section = 'files'; }
  paintNav();
  renderPage();
  applyDeepLink();
  if (S.pillId) focusName(80);
  if (m.focus === FILES_FOCUS) showFilesCard();
  if (m.focus === WELCOME_FOCUS) openWelcome();   // Rondell's first start (core: pure::welcome_opens)
  filesRefresh();   // the nav's indexing row
}

/* Rondell Light has no file search, app launcher or Windows settings pages: nothing offers them */
function fitLight() {
  S.light = true;
  const drop = (list, gone) => { for (let i = list.length; i--;) if (gone(list[i])) list.splice(i, 1); };
  drop(SECTIONS, x => x.id === 'files');
  drop(STEP_ORDER, t => t === 'files');
  STEP_GROUPS.forEach(([, types]) => drop(types, t => t === 'files'));
  drop(RECIPES, r => r.id === 'find_files');
  drop(BASICS, c => !RECIPES.includes(c.r));
  drop(WL_STEPS, s => s === 'files');
  drop(BUILTIN_USES, u => u.text === 'Used for Find files');
  // the lockup's ring in the app icon's ember (tools/brand.js EMBER). On the body: the welcome hides the title bar, and a
  // gradient in what's hidden paints nothing
  document.body.insertAdjacentHTML('beforeend', '<svg class="ember-def" width="0" height="0" aria-hidden="true"><defs><linearGradient id="ember" gradientUnits="userSpaceOnUse" x1="0" y1="407.22" x2="395.73" y2="0"><stop offset="0" stop-color="#ff6a1a"/><stop offset="1" stop-color="#ffd2a6"/></linearGradient></defs></svg>');
  $('#titlebar .lockup').classList.add('ember');   // ("light" beside it shows with it)
}

/* Rondell's focus for the File search card (core SETTINGS_FILES; pill ids have no colon) */
const FILES_FOCUS = ':files';
function showFilesCard() {
  openSection('files');
  const card = $('.fs-card');
  if (card) card.scrollIntoView({ block: 'center' });
}

/* Optional preview deep link: #page=models&ring=<id>&edit=<pill id>&open=1&add=1&dialog=model|reset */
let deep = null, deepUsed = false;
function deepLink() {
  if (deepUsed) return;   // the first load's only: the window shown again starts without it
  deepUsed = true;
  deep = new URLSearchParams(location.hash.replace(/^#/, ''));
  const pg = deep.get('page');
  if (pg && PAGES.some(p => p.id === pg)) S.page = pg;
  if (OLD_PAGES[pg]) S.page = OLD_PAGES[pg];
  if (pg === 'media') S.section = 'media';
  if (S.page === 'settings' && SECTIONS.some(x => x.id === deep.get('section'))) S.section = deep.get('section');
  if (deep.get('ring') && ringById(deep.get('ring'))) S.ringId = deep.get('ring');
  S.deepOpen = deep.get('open') === '1';
}
function applyDeepLink() {
  if (!deep) return;
  const d = deep; deep = null;
  if (d.get('edit') && pillById(d.get('edit'))) openEdit(d.get('edit'));
  else if (d.get('add') != null && S.page === 'rings') openShelf();
  if (d.get('dialog') === 'model') openModelDialog({ model: d.get('model') ? modelById(d.get('model')) : undefined, onSaved: () => paintModInsp() });
  if (d.get('dialog') === 'reset') resetDefaults();
  if (d.get('welcome') != null) openWelcome();
}

function boot() {
  S.loadError = '';
  renderLoading();
  clearTimeout(loadTimer);
  loadTimer = setTimeout(() => { if (!S.ready) { S.loadError = 'The settings window did not get an answer from Rondell.'; renderLoading(); } }, 8000);
  host.post({ op: 'load' });
}

/* The window shown again on the page it kept loaded (op 'shown'): it starts over as a fresh load does, from the file.
   A popup, a tooltip and a key recording close as on a click outside; dialogs, toasts and their exits go at once. */
function resetForShown() {
  anim(document.body, [{ opacity: 0 }, { opacity: 1 }], { duration: 220, easing: easing('--ease-out') });
  document.dispatchEvent(new PointerEvent('pointerdown'));
  closePopup(false);
  while (modals.length) modals[modals.length - 1].close();
  layer().replaceChildren();
  els.toasts.replaceChildren(); toastsOpen = false;
  endWelcome();
  agentReset(); AG.draft = ''; TRY.pill = ''; agyAsked = false;
  PLACES.length = 0;
  Object.assign(S, freshNav());
  for (const k of ['sel', 'modSel', 'sysSel', 'addSlot', 'shelfRing', 'deepOpen']) delete S[k];
  editorHooks = {};
  S.ready = false;
  undoReset();
  navList.scrollTop = 0; els.nav.classList.remove('has-ind');   // (the highlight lands without a glide, the rings tree grows in)
  paintNav();
  boot();
}

/* The window closes: the edit waiting for its save goes first (× and Alt+F4; the welcome window's end). False when it stays */
function closeSettings(ring) {
  if (!flushSave()) return false;   // showing Couldn't save, as when the host can't write it; × again closes it
  // saving: the host waits for the 'saved' reply before it closes the window. ring: then the user's ring opens (welcomeDone)
  host.post({ op: 'close', saving: unsaved > 0, ...(ring ? { ring: true } : {}) });
  if (IS_MOCK) toast({ text: 'In Rondell this closes the window.', ms: 2500 });
  return true;
}

function initShell() {
  els.app = $('#app'); els.view = $('#view'); els.nav = $('#nav');
  els.saved = $('#saved'); els.toasts = $('#toasts');
  initIdx();
  initToasts();
  initTips();
  setKids(els.nav, navInd, navList, navPin);
  // the highlight follows its row when the list scrolls, or changes height (the indexing row under the pinned rows)
  navList.addEventListener('scroll', () => placeNavInd(true), { passive: true });
  new ResizeObserver(() => placeNavInd()).observe(navList);   // (not at once: a page change resizes the list while the highlight glides)
  // up and down arrows move along the nav's pages, rings and pills
  els.nav.addEventListener('keydown', e => {
    const d = e.altKey ? 0 : e.key === 'ArrowDown' ? 1 : e.key === 'ArrowUp' ? -1 : 0, bs = $$('button:not(.nav-fold)', els.nav), i = bs.indexOf(document.activeElement);
    if (!d || i < 0 || !bs[i + d]) return;
    e.preventDefault();
    bs[i + d].focus();
  });
  if (IS_MOCK) document.body.classList.add('mock');
  if (/still=1/.test(location.hash)) document.documentElement.classList.add('still');   // previews: no animations

  const close = closeSettings;
  // a person's click on × asks about a ring's or pill's changes; Alt+F4 clicks it from Rondell (untrusted), which closes
  // the window 1.5 s later whatever happens, so those changes are kept
  // the welcome window's Alt+F4 is its ×: set up, and the window goes
  $('#closeBtn').addEventListener('click', e => { if (WL.on) welcomeDone(true); else if (e.isTrusted) askLeave('ring', close); else { keepPlaces(); close(); } });
  // the whole top band (--bar high, across the nav and every page, whatever it holds or whether it loaded) moves the window,
  // and so does any .drag-zone; buttons, fields and links in it keep their clicks
  let drag = null;
  els.app.addEventListener('pointerdown', e => {
    const band = e.clientY - els.app.getBoundingClientRect().top < (parseFloat(getComputedStyle(els.app).getPropertyValue('--bar')) || 56);
    const zone = e.target.closest('.drag-zone') || (band ? els.app : null);
    if (e.button !== 0 || !zone || e.target.closest('button, input, textarea, select, a, label, [contenteditable], [role="button"], [role="tab"], [role="switch"]')) return;
    // a press on a scrollbar (outside the scroller's client box) scrolls, and selectable text (fields, errors, results) selects
    const t = e.target;
    if ((t.clientWidth && e.offsetX >= t.clientWidth) || (t.clientHeight && e.offsetY >= t.clientHeight) || getComputedStyle(t).userSelect === 'text') return;
    drag = { x: e.screenX, y: e.screenY, zone };
    zone.setPointerCapture(e.pointerId);
  });
  els.app.addEventListener('pointermove', e => {
    if (!drag) return;
    const dx = e.screenX - drag.x, dy = e.screenY - drag.y;
    if (dx || dy) { drag.x = e.screenX; drag.y = e.screenY; host.post({ op: 'drag', dx, dy }); }
  });
  const end = () => { drag = null; };
  els.app.addEventListener('pointerup', end);
  els.app.addEventListener('pointercancel', end);
  els.app.addEventListener('lostpointercapture', end);

  // the page going away keeps what a ring or pill holds (nobody is there to ask)
  window.addEventListener('pagehide', () => { if (!keepPlaces()) flushSave(); });
  // back from a terminal: the Antigravity CLI may be signed in now (only where a page shows it)
  window.addEventListener('focus', () => { if (S.ready && (S.page === 'models' || (agentHost && agentHost.isConnected))) askAgy(); });

  // step cards and rule rows only become draggable while their grip is held
  document.addEventListener('pointerup', () => {
    if (rowDragging) return;
    document.querySelectorAll('.step[draggable="true"]').forEach(x => { x.draggable = false; });
  }, true);

  paintNav();
  boot();
}
window.settingsHost = msg => {
  try { onHost(msg || {}); } catch (e) { console.error('settingsHost', e); }
};
initShell();
