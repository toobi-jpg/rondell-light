/* Settings page (its scripts share one scope: see base.js): Settings → Theme, File search, Chat panel, System and Backup, and Jev. */
'use strict';

/* Settings → Theme (settings theme, named looks, THEMES): the canvas shows the ring's pills, the prompt bar and the answer
   panel in the chosen glass (ringGlass sets what they wear); the inspector has the Look it edits (themePage), Clear, Acrylic, Liquid glass or Flat as choice cards, the chosen
   one's values as slider rows, its Pills section (Same as panels, else the pills' own values; the look's pill and hover colours) and a Reset for them. Every change is saved as you drag, so Rondell's glass follows (not
   this window's: Settings is always stock Acrylic). */
const THEME_ART = (() => {
  // the preview's own wallpaper (bg.jpg), so a card shows the glass the canvas beside it shows; drawn dark (.on-dark)
  // on a light page too, as the native glass is
  const bg = () => '<defs></defs><image href="bg.jpg" width="160" height="100" preserveAspectRatio="xMidYMid slice"/>';
  const shapes = (bar, pill, extra = '') => `<rect x="20" y="24" width="120" height="22" rx="11" ${bar}/><rect x="20" y="56" width="56" height="18" rx="9" ${pill}/><rect x="84" y="56" width="56" height="18" rx="9" ${pill}/>${extra}`;
  const svg = body => `<svg class="art on-dark" viewBox="0 0 160 100" preserveAspectRatio="xMidYMid slice" aria-hidden="true">${body}</svg>`;
  // the wallpaper is a photo (a preview); the glass on it is tokens: the dark ink (.a-ink, --art) at the theme's
  // strength, Flat's --chip and --pop, Liquid's rim and sheen the card's ink (currentColor)
  return {
    clear: svg(bg() + shapes('class="a-ink" fill-opacity=".2"', 'class="a-ink" fill-opacity=".2"')),
    acrylic: svg(bg() + shapes('class="a-ink" fill-opacity=".72"', 'class="a-ink" fill-opacity=".45"')),
    liquid: svg(bg().replace('</defs>', '<linearGradient id="thLr" x1="0" y1="0" x2="1" y2="1"><stop offset=".35" stop-color="currentColor" stop-opacity=".7"/><stop offset=".65" stop-color="currentColor" stop-opacity=".24"/></linearGradient>'
      + '<linearGradient id="thLs" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="currentColor" stop-opacity=".3"/><stop offset=".35" stop-color="currentColor" stop-opacity="0"/></linearGradient></defs>')
      + shapes('class="a-ink" fill-opacity=".38" stroke="url(#thLr)" stroke-width="1.2"', 'class="a-ink" fill-opacity=".32" stroke="url(#thLr)" stroke-width="1.2"')
      + shapes('fill="url(#thLs)"', 'fill="url(#thLs)"')),
    flat: svg(bg() + shapes('class="a-chip"', 'class="a-pop"')),
  };
})();
/* The Quick Search panel as the answer page draws it: a header, two questions with their answers, the follow-up bar. The
   answer panel's page styles it (data attributes on the preview), the Theme page puts the theme's glass on it. */
function qsPanel() {
  return h('div.qs-panel', { 'aria-hidden': 'true' },
    h('div.qs-hd', h('b', 'Quick Search'), h('span.qs-ic', libIcon('pin', 14), libIcon('clock', 14), libIcon('xmark', 14))),
    qsBody(false),
    h('div.qs-comp', 'Ask a follow-up…', h('span.qs-send', libIcon('arrow-up', 14))));
}
/* Two sites' favicons for the preview's sources (Simple Icons paths, as icons-brands.js has them) */
const QS_FAVS = {
  mdn: 'M 21.538 1.1 l -6.745 21.8 h -2.77 L 18.77 1.1 Z M 24 1.1 v 21.8 h -2.462 V 1.1 Z m -12 0 v 21.8 H 9.538 V 1.1 Z m -2.462 0 L 2.77 22.9 H 0 L 6.746 1.1 Z',
  so: 'M 15.725 0 l -1.72 1.277 6.39 8.588 1.716 -1.277 L 15.725 0 z m -3.94 3.418 l -1.369 1.644 8.225 6.85 1.369 -1.644 -8.225 -6.85 z m -3.15 4.465 l -0.905 1.94 9.702 4.517 0.904 -1.94 -9.701 -4.517 z m -1.85 4.86 l -0.44 2.093 10.473 2.201 0.44 -2.092 -10.473 -2.203 z M 1.89 15.47 V 24 h 19.19 v -8.53 h -2.133 v 6.397 H 4.021 v -6.396 H 1.89 z m 4.265 2.133 v 2.13 h 10.66 v -2.13 H 6.154 Z',
};
/* The panel's answers; ou (panel.openui): one answer as the page draws it with OpenUI, a sentence and a LineChart,
   copied by hand like the rest (B8) */
function qsBody(ou) {
  const q = t => h('div.qs-q', t);
  const who = () => h('div.qs-model', h('i', logo('claude', 14)), 'Haiku');
  // the sources' icons: each site's letter under its favicon (stand-ins: Simple Icons' MDN and Stack Overflow marks),
  // the favicons hidden while Source icons is off (data-favicons)
  const fav = (c, d) => h('i', { html: `${c}<svg viewBox="0 0 24 24" aria-hidden="true"><path d="${d}"/></svg>` });
  const meta = () => h('div.qs-meta', ico('copy', 12), h('span.qs-src', h('span.qs-fav', fav('m', QS_FAVS.mdn), fav('s', QS_FAVS.so)), '2 sources'), h('span.qs-st', '0.8 s'));
  if (ou) return h('div.qs-body', q('Bitcoin’s average price by year'), who(),
    h('div.qs-a', h('p', 'It rose from about $270 to over $100,000.'), qsLineChart()), meta());
  return h('div.qs-body',
      q('What does idempotent mean?'), who(),
      h('div.qs-a', h('p', 'An operation is ', h('b', 'idempotent'), ' when doing it again changes nothing. Setting a value is; adding to it is not.'),
        h('ul', h('li', 'Safe to retry after a timeout.'), h('li', h('code', 'PUT'), ' and ', h('code', 'DELETE'), ' are, ', h('code', 'POST'), ' usually is not.'))), meta(),
      q('Give me one example'), who(),
      h('div.qs-a', h('p', 'Pressing a lift’s call button five times is the same as pressing it once.')), meta());
}
/* OpenUI's LineChart (openui-styles.css .openui-line-chart-*): its y-axis title, dashed grid, ticks, a 2 px monotone line
   in the palette's middle blue (one series), x-axis title and legend */
function qsLineChart() {
  const avg = [272, 568, 4000, 7500, 7400, 11100, 47400, 28200, 28900, 65900, 101000];
  const x = i => 40 + i * 23, y = v => 104 - v * 9.8e-4;
  const grid = [0, 20, 40, 60, 80, 100].map(k => `<line class="g" x1="36" x2="276" y1="${y(k * 1e3)}" y2="${y(k * 1e3)}"/>`
    + `<text x="30" y="${y(k * 1e3) + 3.5}" text-anchor="end">${k ? k + 'K' : 0}</text>`).join('');
  const years = avg.map((_, i) => i % 2 ? '' : `<text x="${x(i)}" y="120" text-anchor="middle">${2015 + i}</text>`).join('');
  // the library's curve (monotone X): tangents from the neighbouring slopes, flat where the slope turns
  const P = avg.map((v, i) => [x(i), y(v)]), d = P.slice(1).map((p, i) => (p[1] - P[i][1]) / 23);
  const m = P.map((_, i) => i === 0 ? d[0] : i === d.length ? d[i - 1] : d[i - 1] * d[i] <= 0 ? 0 : 2 / (1 / d[i - 1] + 1 / d[i]));
  const f = n => n.toFixed(1);
  const line = `<path class="ln" d="M${f(P[0][0])},${f(P[0][1])}${P.slice(1).map(([x1, y1], i) => `C${f(P[i][0] + 23 / 3)},${f(P[i][1] + m[i] * 23 / 3)} ${f(x1 - 23 / 3)},${f(y1 - m[i + 1] * 23 / 3)} ${f(x1)},${f(y1)}`).join('')}"/>`;
  return h('div.qs-lc', h('span', 'Average price (USD)'),
    h('div', { html: `<svg viewBox="0 0 288 140" aria-hidden="true">${grid}${years}${line}<text class="t" x="158" y="137" text-anchor="middle">Year</text></svg>` }),
    h('span.qs-lg', h('i'), 'Average price (USD)'));
}
const previewChip = () => h('span.badge.pv-chip', libIcon('eye', 12), 'Preview');
const TP_W = 720, TP_H = 760, TP_PAD = 24, TP_CHIP = 40;   // the stage (settings.css .tp-stage); the chip's strip: 16 + its 22 + 2
function themePreview() {
  const pill = (label, name, hot) => h('div.rpill.static' + (hot ? '.hot' : ''), { style: hot ? colorVars('#4285f4') : colorVars('#d97757') }, logo(name, 16), h('span.rl', label));
  // the pieces sit on a fixed stage (.tp-stage, TP_W × TP_H) scaled to the canvas, so they never overlap; the chip keeps a
  // strip of its own under it
  const stage = h('div.tp-stage',
    h('div.tp-pills', pill('Summarize', 'claude'), pill('Improve', 'claude'), pill('Ask AI', 'gemini'), pill('Translate', 'gemini', true)),
    h('div.tp-bar.gl', h('span', 'Ask anything…'), h('span.tp-send', libIcon('arrow-up', 16))), notesPanel(),
    h('div.tp-ans.gl', qsPanel()));
  const prev = h('div.th-prev', { 'aria-hidden': 'true' }, stage, previewChip());
  new ResizeObserver(() => {
    const w = prev.clientWidth, ht = prev.clientHeight - TP_CHIP;
    const k = Math.min(1, (w - 2 * TP_PAD) / TP_W, (ht - 2 * TP_PAD) / TP_H);
    stage.style.transform = `translate(${Math.round((w - TP_W * k) / 2)}px, ${Math.round((ht - TP_H * k) / 2)}px) scale(${k})`;
  }).observe(prev);
  return prev;
}
// why Windows can't blur (the host's noBlur): the Theme page's warn mark after its values' heading
const NO_BLUR = { windows10: 'Glass needs Windows 11.', effects: 'Glass needs Transparency effects on in Windows: Settings → Personalization → Colors.' };
/* Its Look (themeLook): Global (settings theme) or a named look (settings looks; lookOf); everything under it edits that
   look. New look… copies the one shown and names it "Look 2" (the next free number) in its Name row, which renames it;
   Used by counts its rings and actions; Delete look puts them back on Global or their ring's look. */
function themePage() {
  if (themeLook !== 'global' && !hasLook(themeLook)) themeLook = 'global';
  const looks = S.settings.looks, look = () => looks.find(l => l.id === themeLook);
  let th = look() ? look().theme : S.settings.theme;
  // RustyFiles' look has taken Global's place (S.look): Global's values are shown, dimmed
  const taken = () => S.look && !look();
  // where Windows can't blur (S.noBlur) Rondell draws Flat whatever the saved name: the page shows and edits Flat then
  const used = () => S.noBlur ? 'flat' : th.name;
  const fields = h('div.th-fields.grp-rows', { role: 'group', 'aria-label': 'Theme values' });   // the sliders: one inspector group
  const pills = h('div.th-pills.grp-rows', { role: 'group', 'aria-label': 'Pills' });   // its Pills section: Same as panels, the pills' own sliders, their colours
  const head = h('h3.gh');
  // why it's Flat where Windows can't blur: a warn mark after the heading
  const glass = S.noBlur && NO_BLUR[S.noBlur] ? helpTip(NO_BLUR[S.noBlur], false, 'No glass') : null;
  const spoken = { '%': 'percent', ' px': 'pixels', '': '' };
  function paint() {
    const v = th[used()];
    setKids(head, THEMES[used()].name, glass);
    const field = ([key, label, lo, hi, unit]) => {
      const id = nid('f'), off = THEME_LATER.includes(key);
      const out = h('output', { for: id });
      const input = h('input', { id, type: 'range', min: String(lo), max: String(hi), step: '1', disabled: off, ...(off ? { 'aria-description': 'Not in the app yet' } : {}),
        oninput: () => { set(+input.value); touch(); ringGlass(prev, false, th); pillRow.lastChild.paint(); } });
      const set = x => { v[key] = x; input.value = x; out.textContent = x + unit; input.style.setProperty('--fill', ((x - lo) / (hi - lo) * 100) + '%'); input.setAttribute('aria-valuetext', `${x} ${spoken[unit]}`.trim()); };
      set(v[key]);
      return h('div.rl-field' + (off ? '.off' : ''), off ? { title: 'Not in the app yet' } : null, h('label', { for: id }, label), h('div.slider-row', input, out));
    };
    const rows = THEMES[used()].rows, own = rows.filter(r => PILL_KEYS.includes(r[0])).map(field);
    setKids(fields, rows.filter(r => !PILL_KEYS.includes(r[0])).map(field));
    // Pills: Same as panels (the values above) or their own, kept while hidden
    const show = () => own.forEach(f => { f.hidden = v.pillsInherit; });
    show();
    // Colour and Hover colour, the look's (root, every kind's): Auto (the kind's base; the model's colour) or one of your own
    const colorRow = (key, text, name, label, dot, seed) => {
      const id = nid('pc');
      const seg = colorSeg({ labelledby: id, name, label, dot, seed,
        get: () => th[key] || '', set: c => { if (c) th[key] = c; else delete th[key]; touch(); ringGlass(prev, false, th); paintHot(); } });
      return h('div.pp-row', h('span.pp-l', { id }, text), seg);
    };
    const base = () => th.name === 'flat' ? `hsl(30 3% ${v.pillsInherit ? v.light : v.pillLight}%)` : th.name === 'clear' ? 'rgb(0 0 0)' : 'rgb(30 29 28)';
    const models = () => `conic-gradient(${['claude', 'gemini', 'local'].map((k, i) => `${(S.settings.pillColors || {})[k] || PILL_FAMILIES[k].color} 0 ${Math.round((i + 1) * 100 / 3)}%`).join(', ')})`;
    const pillRow = colorRow('pillColor', 'Colour', 'Theme', 'Theme colour', base, '#1e1d1c');
    setKids(pills, switchRow('Same as panels', null, v.pillsInherit, on => { v.pillsInherit = on; show(); touch(); ringGlass(prev, false, th); pillRow.lastChild.paint(); },
      'Pills take the panels’ tint (Flat: lightness), set above.'), ...own,
      pillRow, colorRow('hoverColor', 'Hover colour', 'Model', 'Model colours', models, PILL_FAMILIES.gemini.color));
    paintHot();
  }
  // the preview's hot pill: the look's hover colour, else its model's
  const paintHot = () => { const hot = $('.rpill.hot', prev); if (hot) hot.style.cssText = colorVars(th.hoverColor || '#4285f4'); };
  const reset = h('button.btn.ghost', { type: 'button', onclick: () => { th[used()] = themeDefaults(used()); touch(); ringGlass(prev, false, th); paint(); } }, ico('reset', 14), 'Reset');
  const prev = themePreview(), insp = h('aside.insp.th-card', { 'aria-label': 'Theme' });
  // a named look's users: rings that pick it, actions that pick it
  const usedBy = id => {
    const rings = S.settings.rings.filter(r => r.lookId === id).length, acts = S.settings.rings.flatMap(r => r.pills).filter(p => p.lookId === id).length;
    const n = (k, one) => `${k} ${one}${k === 1 ? '' : 's'}`;
    return rings || acts ? [rings ? n(rings, 'ring') : '', acts ? n(acts, 'pill') : ''].filter(Boolean).join(' · ') : 'None';
  };
  const go = id => { themeLook = id; th = look() ? look().theme : S.settings.theme; build(); };
  const newLook = () => {
    const names = new Set(looks.map(l => l.name));
    let k = 2;
    while (names.has('Look ' + k)) k++;
    const id = 'lk-' + Math.random().toString(36).slice(2, 8);
    looks.push({ id, name: 'Look ' + k, theme: clone(th) });
    touch(); go(id);
    const f = $('#lookName', insp);
    if (f) { f.focus(); f.select(); }
  };
  const delLook = l => confirmDialog({ at: document.activeElement, title: `Delete “${l.name}”?`, okLabel: 'Delete', danger: true,
    text: 'Rings and pills that use it go back to Global or their ring’s look.',
    onOk: () => {
      looks.splice(looks.indexOf(l), 1);
      for (const r of [...S.settings.rings, ...S.settings.library.rings]) {
        if (r.lookId === l.id) delete r.lookId;
        for (const p of r.pills) if (p.lookId === l.id) delete p.lookId;
      }
      for (const p of S.settings.library.pills) if (p.lookId === l.id) delete p.lookId;
      touch(); go('global');
    } });
  function build() {
    const l = look();
    const dd = dropdown({ labelledby: 'themeLookLbl', cls: 'inline', value: themeLook,
      items: () => [{ value: 'global', label: 'Global' }, ...looks.map(x => ({ value: x.id, label: x.name }))],
      footer: [{ label: 'New look…', icon: 'plus', onClick: newLook }], onChange: go });
    const name = l && h('input.input#lookName', { type: 'text', maxlength: '28', value: l.name, autocomplete: 'off', 'aria-label': 'Look name',
      onkeydown: e => { if (e.key === 'Enter') name.blur(); },
      onchange: () => { const v = name.value.trim(); if (!v) { name.value = l.name; return; } l.name = v; touch(); dd.setValue(themeLook); } });
    const lookRows = h('div.ed-rows.th-look', h('div.pp-row', h('span.pp-l#themeLookLbl', 'Look'), dd),
      l ? [h('div.pp-row', h('span.pp-l', 'Name'), name), h('div.pp-row', h('span.pp-l', 'Used by'), h('span.badge.th-used', usedBy(l.id)))] : null);
    const pick = radios({
      label: 'Theme', wrapCls: 'mode-row', btnCls: 'mode-card', value: used(),
      options: Object.entries(THEMES).map(([value, T]) => ({ value, disabled: !!S.noBlur && value !== 'flat', content: [h('b', T.name), h('span', { html: THEME_ART[value] })] })),
      onChange: v => { th.name = v; touch(); ringGlass(prev, false, th); paint(); },
    });
    const del = l && h('button.btn.ghost.danger', { type: 'button', onclick: () => delLook(l) }, ico('trash', 14), 'Delete look');
    const follow = S.rustyfiles && h('div.ed-rows.th-follow', switchRow('Follow RustyFiles', null, S.settings.rustyfilesLook, on => { S.settings.rustyfilesLook = on; touch(); },
      'Rondell takes its colours, font, text size and glass from RustyFiles. A ring or pill with a look of its own keeps that look.'));
    paint();
    ringGlass(prev, false, taken() ? S.look.theme : th);
    const values = [pick, h('section.grp', head, fields), h('section.grp', h('h3.gh', 'Pills'), pills)];
    setKids(insp, follow, lookRows, values, h('div.insp-foot', del, reset));
    [...values, reset].forEach(el => el.classList.remove('fixed'));
    if (taken()) { fixed(...values); reset.disabled = true; } else reset.disabled = false;
  }
  build();
  return { cls: '.pv-desk', canvas: prev, insp };
}

/* Settings → File search (core/files): on/off, how far the index is, its own pause, the folders (none: the home
   folder), what it skips, the embedding model when it's missing, and Delete index. Rondell sends filesStatus as it
   indexes (at most once a second). */
let filesSeq = 0;
const nf = n => Number(n || 0).toLocaleString('en-US');
const FILES_WHY = { paused: 'paused', fullscreen: 'paused for a full-screen app', saver: 'paused for Battery Saver', battery: 'paused on battery', memory: 'paused, low on memory' };
function filesRefresh() { host.post({ op: 'filesStatus', id: ++filesSeq }); }
function filesDelete() { host.post({ op: 'filesDelete', id: ++filesSeq }); }
function onFiles(m) {
  S.files = m;
  if (!(m.model && m.model.download)) S.filesDl = null;   // its download ended (or was cancelled)
  if (m.deleteError) toast({ text: `Couldn't delete the index: ${m.deleteError}`, action: { label: 'Try again', onClick: filesDelete } });
  if (S.paintFiles) S.paintFiles();
  paintIdx();
}
// Search by meaning's download while it runs (a click's or Rondell's own): {phase, got, total}, and its percentage
const filesDl = st => { const m = st.model; return m && ((S.filesDl && S.filesDl.model === m.id ? S.filesDl : null) || (m.download && { model: m.id, ...m.download })); };
const dlPct = dl => Math.floor(dl.got / Math.max(1, dl.total) * 100);
/* The nav's last row: how far the index is, its pause, and a click to File search. Painted in place on every push, so
   focus and clicks survive; the card's line is only its tooltip and accessible name */
const kNum = n => (n = Number(n || 0)) < 1000 ? String(n) : n < 1e4 ? Math.floor(n / 100) / 10 + 'k' : n < 1e6 ? Math.floor(n / 1000) + 'k' : Math.floor(n / 1e5) / 10 + 'M';
const IDX_PHASE = { reading: 'Indexing files', embedding: 'Indexing files', ocr: 'Reading image text', describing: 'Indexing images' };
// {label, count, f (0..1), ring: '' | dim | still | off | spin, dot: ok | warn | bad, btn: pause | resume}; null: hidden
function idxView(st) {
  if (!st || !st.on || st.state === 'off') return null;
  if (st.state === 'error') return { label: 'Indexing stopped', dot: 'bad' };
  const walking = st.state === 'walking' || st.phase === 'walking';
  // The phase's own progress; without a phase (an older host) the card's counts
  const total = st.phase ? st.total : st.files, done = st.phase ? st.done : st.model && st.model.ready ? st.embedded : st.read;
  const f = total ? Math.min(1, done / total) : 0, count = walking ? kNum(st.found) : total ? `${kNum(done)} / ${kNum(total)}` : '';
  if (st.paused) return { label: 'Indexing paused', ring: 'off', f, count, btn: 'resume' };
  if (walking) return { label: 'Finding files', ring: 'spin', count, btn: 'pause' };
  // A failed embedding waits for its retry (state done, files left): nothing runs, so nothing to pause
  if (st.state === 'done' && st.model && st.model.ready && st.embedded < st.files)
    return { label: 'Indexing on hold', ring: 'still', f: st.embedded / st.files, count: `${kNum(st.embedded)} / ${kNum(st.files)}` };
  const dl = st.waitModel && filesDl(st);
  if (dl && (st.phase ? st.phase === 'done' : st.state === 'done')) return { label: 'Search is downloading', ring: '', f: dlPct(dl) / 100, count: `${dlPct(dl)}%` };
  if (st.phase ? st.phase === 'done' : st.state === 'done')
    return st.waitModel ? { label: 'Search needs download', dot: 'warn' } : { label: 'Index up to date', dot: 'ok', count: st.files ? kNum(st.files) : '' };
  // Off for a full-screen app, Battery Saver, or models waiting for memory or power
  if (st.level === 'off' || st.state === 'paused') return { label: 'Indexing on hold', ring: 'still', f, count, btn: 'pause' };
  return { label: IDX_PHASE[st.phase] || 'Indexing files', ring: st.level === 'low' ? 'dim' : '', f, count, btn: 'pause' };
}
const IDX_C = 2 * Math.PI * 7;
// From Index up to date, a little work never shows (a rescan sends every new or saved file as indexing, then done): the
// row stays up to date for IDX_HOLD ms, or IDX_SMALL_HOLD while at most IDX_SMALL files are left (then a stuck file shows)
const IDX_SMALL = 20, IDX_HOLD = 3000, IDX_SMALL_HOLD = 60000;
const idx = {};
function initIdx() {
  idx.mark = h('span.ix-mark', { html: '<svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke-width="2" stroke-linecap="round" aria-hidden="true"><circle class="tr" cx="8" cy="8" r="7"/><circle class="arc" cx="8" cy="8" r="7"/></svg>' }, h('i.sdot'));
  idx.label = h('span.ix-l'); idx.count = h('span.ix-n');
  idx.go = h('button.ix-go', { type: 'button', onclick: showFilesCard }, idx.mark, idx.label, idx.count);
  idx.bar = h('div.progress', { 'aria-hidden': 'true' }, h('i'));
  idx.btn = h('button.icon-btn.ix-btn', { type: 'button', onclick: () => host.post({ op: 'filesPause', paused: !(S.files && S.files.paused) }) });
  idx.row = h('div.ix', { hidden: true }, idx.go, idx.bar, idx.btn);
  $('.side-foot').prepend(idx.row);
}
function paintIdx() {
  let st = S.files, v = S.ready && idxView(st);
  if (v && v.dot === 'ok') { idx.done = st; idx.since = 0; }
  else if (v && idx.done && !v.dot && v.btn !== 'resume' && !st.waitModel) {   // work after up to date (a pause, error or download shows at once)
    const walking = st.state === 'walking' || st.phase === 'walking', got = st.model && st.model.ready ? st.embedded : st.read;
    const left = walking ? Infinity : Math.max(st.phase && st.phase !== 'done' ? st.total - st.done : 0, st.files - got);
    const now = Date.now(), hold = left <= IDX_SMALL ? IDX_SMALL_HOLD : IDX_HOLD;
    idx.since = idx.since || now;
    if (now - idx.since < hold) {
      clearTimeout(idx.timer); idx.timer = setTimeout(paintIdx, hold - (now - idx.since));
      st = idx.done; v = idxView(st);
    } else idx.done = null;
  } else idx.done = null;
  idx.row.hidden = !v;
  if (!v) return;
  idx.label.textContent = v.label;
  idx.count.textContent = v.count || '';
  idx.bar.hidden = !!v.dot || v.ring === 'spin';
  idx.bar.firstChild.style.transform = `translateX(${Math.round((v.f || 0) * 100) - 100}%)`;
  idx.mark.dataset.look = v.dot ? 'dot' : v.ring || 'on';
  idx.mark.dataset.value = v.dot ? '' : String(Math.round((v.f || 0) * 100));
  $('.sdot', idx.mark).className = 'sdot ' + (v.dot || '');
  const len = v.ring === 'spin' ? IDX_C * .28 : IDX_C * (v.f || 0), arc = $('.arc', idx.mark);
  arc.style.strokeDasharray = `${len} ${IDX_C}`;
  arc.style.opacity = len ? '' : '0';
  // A tooltip on screen holds the title in data-tip (initTips)
  const line = filesLine(st);
  if (idx.go.hasAttribute('title') || !idx.go.dataset.tip) idx.go.title = line; else idx.go.dataset.tip = line;
  idx.go.setAttribute('aria-label', `${v.label}: ${line}`);
  idx.btn.hidden = !v.btn;
  if (v.btn && idx.btn.dataset.kind !== v.btn) {
    idx.btn.dataset.kind = v.btn;
    const word = v.btn === 'pause' ? 'Pause' : 'Resume';
    setKids(idx.btn, ico(v.btn === 'pause' ? 'pause' : 'play', 14));
    idx.btn.title = word; idx.btn.setAttribute('aria-label', word + ' indexing');
  }
}
/* The first folder added to none (= the home folder) comes with the home folder, so it's still searched until it's
   removed; not in the welcome, whose Choose folders is the other choice to the home folder */
function onFilesFolder(m) {
  const r = S.settings.files.roots, same = (a, b) => a.toLowerCase() === b.toLowerCase(), home = S.files && S.files.home;
  // a share or a mapped network drive (local: false) would be dropped on save (store::local_root), never searched
  if (m.path && (!localRoot(m.path) || m.local === false)) toast({ text: "Network folders can't be searched.", ms: 5000 });
  else if (m.path && !r.some(x => same(x, m.path))) {
    if (!r.length && !WL.on && home && !same(home, m.path)) r.push(home);
    r.push(m.path); touch();
  }
  if (S.paintFiles) S.paintFiles();
  if (WL.on) paintWelcome();   // the welcome window's Choose folders
}
/* "12,340 of 50,000 files · paused on battery" */
function filesLine(st) {
  if (st.state === 'walking') return `Listing files… ${nf(st.found)} found`;
  if (st.state === 'error') return st.error || 'Something went wrong (rondell.log)';
  // With the embedding model: how many are embedded; without it, how many are read
  const got = st.model && st.model.ready ? st.embedded : st.read, done = got >= st.files;
  const count = !st.files ? 'No files yet' : done ? `${nf(st.files)} files` : `${nf(got)} of ${nf(st.files)} files`;
  const tail = st.state === 'paused' ? FILES_WHY[st.why] || 'paused' : done && st.files ? 'up to date' : '';
  return count + (tail ? ' · ' + tail : '');
}
function filesPage() {
  const fsc = S.settings.files;
  // On/off is the list's first row (a page header holds only its title)
  const onRow = switchRow('File search', null, fsc.on, v => { fsc.on = v; touch(); flushSave(); filesRefresh(); paint(); },
    'Reads the files in your folders so Find files can search their names and text.');
  const sw = onRow.querySelector('.switch');
  // Index images (files.images), shown while on once something reads it (IMAGES_READ; till then a switch that does
  // nothing stays hidden): pictures are read with a built-in model's image part, one download with its model, so
  // turning it on asks for that model when none is here. Built once (a status push keeps its focus); its line and
  // buttons follow the download (paintImages)
  const IMAGES_READ = false;
  const imgNeed = h('span'), imgAct = h('span.fs-img-act');
  const imgRow = switchRow('Index images', imgNeed, fsc.images, v => { fsc.images = v; touch(); paintImages(); if (v) askImagePart(); },
    'Finds photos and screenshots by what they show. A built-in model reads them, on this PC.');
  imgRow.classList.add('fs-images');
  imgRow.insertBefore(imgAct, imgRow.querySelector('.switch'));
  let imgKey = '';   // what the line and buttons were last built from (the percent is set in place)
  function paintImages() {
    imgRow.hidden = !fsc.on || !IMAGES_READ;
    const m = fsc.on && fsc.images ? imagePart() : null;
    const busy = !!m && (m.state === 'downloading' || m.state === 'checking');
    const pct = busy && (m.state === 'checking' ? 'Checking…' : `${Math.floor(m.got / Math.max(1, m.total) * 100)}%`);
    const key = JSON.stringify(m && [m.id, m.state, m.error, busy || m.state === 'partial' ? 0 : m.bytes]);
    if (key === imgKey) { const p = $('.b-pct', imgAct); if (p) p.textContent = pct; return; }
    imgKey = key;
    imgNeed.parentElement.hidden = !m;
    imgNeed.textContent = !m ? '' : m.error || (busy ? `Downloading ${m.name}`
      : m.state === 'installed' ? `${m.name} is off.` : `Needs ${m.name}: a ${fmtGb(m.bytes - (m.state === 'partial' ? m.got : 0))} download.`);
    const own = f => e => { e.stopPropagation(); f(); };   // (the row's click is the switch's)
    setKids(imgAct, !m ? null : busy ? [h('span.b-pct', pct),
      h('button.icon-btn.b-cancel', { type: 'button', 'aria-label': 'Cancel the download', title: 'Cancel', onclick: own(() => host.post({ op: 'builtinCancel', model: m.id })) }, ico('close', 16))]
      : h('button.btn.sm', { type: 'button', onclick: own(() => getImagePart(m)) }, m.state === 'installed' ? 'Turn on' : [ico('download', 14), 'Download']));
  }
  const getImagePart = m => getImagePartOf(m, () => { paintImages(); refocus('.b-cancel', imgAct); });   // the focused Download became Cancel
  const askImagePart = () => askImagePartOf(() => fsc.images, paintImages);
  S.paintImages = () => { if (imgRow.isConnected) paintImages(); else S.paintImages = null; };
  // files.preview: the find bar opens with its preview panel (F1 or the eye toggles it there), shown while on
  const prevRow = switchRow('Preview', null, fsc.preview, v => { fsc.preview = v; touch(); },
    'Find files shows the picked file in a panel beside the list. F1 or the eye button shows or hides it.');
  prevRow.classList.add('fs-preview');
  const body = h('div.fs-body');
  const excl = chipInput({ values: fsc.exclude, label: 'Skip', placeholder: 'For example: D:\\Archive or *.iso', onChange: touch });
  // Folders (a list, Add folder… under it, as Add model) and Skip are sections of their own under the list, shown while on
  const roots = h('div.lg.fs-roots', { role: 'group', 'aria-labelledby': 'fsFoldLbl' });
  const addFolder = h('button.btn.ghost.sm', { type: 'button', onclick: () => host.post({ op: 'filesFolder' }) }, ico('plus', 13), 'Add folder…');
  const foldSec = h('section.fs-sec', h('h3.gh#fsFoldLbl', { title: 'Other drives too' }, 'Folders'), roots, addFolder);
  let rootsKey = '';   // what the folder rows were last built from
  // the Search by meaning row's warn marks, built once and said with sayTip; the row is rebuilt only when modelKey changes,
  // so a status push (about once a second) keeps a focused mark and doesn't announce it again
  const dlFail = helpTip('', false, 'Download failed'), notWorking = helpTip('', false, 'Not working');
  let model = null, modelKey = '';
  const skipSec = h('section.fs-sec', h('h3.gh', { title: 'Folders, names or patterns' }, 'Skip'), excl);
  // files.battery: what indexing does on battery (gate.rs). Its own row, out of body (rebuilt on every status push), so
  // its list stays open
  const battery = h('div.io-row.fs-battery', h('span.sw-text#fsBattLbl', 'On battery'),
    helpTip('What file search does on battery; Battery Saver and full-screen apps always pause it.', true),
    dropdown({ labelledby: 'fsBattLbl', value: fsc.battery, cls: 'inline', onChange: v => { fsc.battery = v; touch(); },
      items: () => [{ value: 'pause', label: 'Pause', sub: 'Nothing runs on battery' }, { value: 'light', label: 'Light', sub: 'Reads files slowly; search by meaning waits for power' },
        { value: 'full', label: 'Full speed', sub: 'As when plugged in' }] }));
  function paint() {
    paintImages();
    const st = S.files || { state: 'walking', found: 0 };
    battery.hidden = prevRow.hidden = !fsc.on;
    // Off: Delete index while there's one (what it read stays on this PC until then)
    const index = h('div.io-row', h('span.sw-text', 'Index'), h('span.r-v', `${st.bytes ? fmtGb(st.bytes) : 'Nothing yet'}`),
      h('button.btn.sm.danger', { type: 'button', disabled: !st.bytes, onclick: deleteIndex }, ico('trash', 14), 'Delete index'));
    if (!fsc.on) { setKids(body, st.bytes ? index : null); foldSec.hidden = skipSec.hidden = true; return; }
    const ready = st.model && st.model.ready;
    const running = st.state !== 'off' && st.state !== 'error';
    const pct = st.files ? Math.floor((ready ? st.embedded : st.read) / st.files * 100) : 0;
    const bar = running && pct < 100 ? h('span.progress', { role: 'progressbar', 'aria-label': 'Indexed', 'aria-valuemin': '0', 'aria-valuemax': '100', 'aria-valuenow': String(pct) },
      h('i', { style: `transform:translateX(${pct - 100}%)` })) : null;
    // Pause while there's work (walking, indexing, waiting for you); Resume while the user's pause holds; none when done.
    // The nav row's rule (idxView), so the two buttons never disagree
    const btn = (idxView(st) || {}).btn;
    const pause = btn ? h('button.btn.sm.fs-pause', { type: 'button', onclick: () => host.post({ op: 'filesPause', paused: !st.paused }) }, ico(btn === 'pause' ? 'pause' : 'play', 14), btn === 'pause' ? 'Pause' : 'Resume') : null;
    const status = h('div.fs-status', { role: 'status', 'aria-live': 'polite' }, bar ? null : h('i.sdot.' + (st.state === 'error' ? 'bad' : 'ok')),
      h('span.fs-line' + (st.state === 'error' ? '.bad' : ''), filesLine(st)), pause, bar);
    // File search's one download: the embedding model (search by meaning) and the reranker (the best order), with its
    // progress (a click's or Rondell's own), Cancel, and its last error with Download again
    const fm = st.model;
    const dl = filesDl(st);
    // Switched off under Built-in models: its files are here, so on again needs no download
    const mk = !fm ? '' : fm.off ? JSON.stringify(['off', fm.id]) : !ready || fm.complete === false ? JSON.stringify(['dl', fm.id, !!ready, fm.bytes, !!dl])
      : ready && st.error && st.state !== 'error' ? 'wait' : '';
    if (mk !== modelKey) {
      modelKey = mk;
      const why = fm && (ready ? `Needs a ${fmtGb(fm.bytes)} download for the best order.` : `Needs a ${fmtGb(fm.bytes)} download. Names and text work without it.`);
      model = !mk ? null : fm.off ? h('div.io-row.fs-model', h('span.sw-text', 'Search by meaning'),
        h('button.btn.sm', { type: 'button', onclick: () => { builtinOn(fm.id, true); filesRefresh(); } }, 'Turn on'))
        // its last error: a warn mark after the button
        : mk !== 'wait' ? h('div.io-row.fs-model', h('span.sw-text', { title: why }, 'Search by meaning'),
          dl ? h('span.b-pct') : null,
          dl ? h('button.icon-btn.b-cancel', { type: 'button', 'aria-label': 'Cancel the download', title: 'Cancel', onclick: () => host.post({ op: 'builtinCancel', model: fm.id }) }, ico('close', 16))
            : h('button.btn.sm', { type: 'button', onclick: () => { S.filesDl = { model: fm.id, got: 0, total: 1 }; builtinOn(fm.id, true); paint(); host.post({ op: 'builtinDownload', model: fm.id }); } }, ico('download', 14), 'Download'),
          dlFail)
        // The model is there but embedding fails (its server won't start): Rondell tries again later, less and less often
        : h('div.io-row', h('span.sw-text', 'Search by meaning'), notWorking);
    }
    if (dl && model) { const p = $('.b-pct', model); if (p) p.textContent = dl.phase === 'checking' ? 'Checking…' : `${dlPct(dl)}%`; }
    sayTip(dlFail, mk.startsWith('["dl"') && fm.error || '');
    sayTip(notWorking, mk === 'wait' ? `Waiting to try again: ${st.error}` : '');
    // The folders as Rust walks them, a list row each: none is the home folder (a row with no ×); the home folder by name
    const isHome = r => st.home && r.toLowerCase() === st.home.toLowerCase();
    const folder = (r, name, rm) => h('div.lrow' + (name ? '.fs-home' : ''), { title: r }, h('span.ico-c', libIcon('folder', 16)), h('span.nm.cut', name || r), rm);
    // Rebuilt only when the folders or the home folder change: a status push (up to once a second) keeps a focused ×.
    // A removal moves focus to the next row's ×, else Add folder…
    const key = JSON.stringify([fsc.roots, st.home || '']);
    if (key !== rootsKey) {
      rootsKey = key;
      setKids(roots, fsc.roots.length ? fsc.roots.map((r, i) => folder(r, isHome(r) && 'Your home folder',
        h('button.icon-btn.sm', { type: 'button', 'aria-label': `Remove ${isHome(r) ? 'your home folder' : r}`, title: 'Remove', onclick: () => {
          fsc.roots.splice(i, 1); touch(); paint();
          (roots.querySelectorAll('button')[i] || addFolder).focus();
        } }, ico('close', 12))))
        : folder(st.home || '', 'Your home folder', null));
    }
    // The pill that asks it, until one has a Find files step
    const pill = allPills().some(p => pillSteps(p).some(st => st.type === 'files')) ? null
      : h('div.io-row.fs-pill', h('span.sw-text', { title: 'Ask for a file from the ring you get with nothing selected' }, 'Find files pill'),
        h('button.btn.sm', { type: 'button', onclick: addFindFiles }, ico('plus', 14), 'Add pill'));
    // (not setKids: the model row stays put, so its focused mark keeps the focus)
    const kids = [status, model, pill, index].filter(Boolean);
    [...body.children].forEach(c => { if (!kids.includes(c)) c.remove(); });
    kids.forEach((k, i) => { if (body.children[i] !== k) body.insertBefore(k, body.children[i] || null); });
    foldSec.hidden = skipSec.hidden = false;
  }
  // Into the ring for when nothing is selected (at its end), where the bar asks what to find
  function addFindFiles() {
    const rule = S.settings.rules.find(r => r.when === 'nothing' && ringById(r.ring));
    const rg = rule ? ringById(rule.ring) : curRing();
    if (!rg) return;
    // A full ring: nothing is added (a tap-only pill there would be out of reach); the shelf can replace one
    if (!ringRoom(rg)) {
      toast({ text: `${trunc(rg.name || 'That ring', 20)} is full`, ms: 5000, action: { label: 'Open ring', onClick: () => { S.ringId = rg.id; go('rings'); } } });
      return;
    }
    undoBreak();
    const b = RECIPES.find(r => r.id === 'find_files').build(ringKind(rg));
    const p = normPill({ label: b.label, icon: 'auto', input: b.input || 'none', hint: b.hint || '', steps: b.steps });
    insertPill(rg, p);
    touch();
    paint();
    toast({ text: `Added “Find files” to ${trunc(rg.name || 'the ring', 20)}`, ms: 4000, action: { label: 'Edit', onClick: () => openPill(p.id) } });
  }
  function deleteIndex() {
    confirmDialog({
      at: document.activeElement, title: 'Delete the index?', okLabel: 'Delete index', danger: true,
      text: `${fsc.on ? 'File search turns off and what it' : 'What file search'} has read is deleted from this PC. Your files stay as they are.`,
      onOk: () => { fsc.on = false; sw.setAttribute('aria-checked', 'false'); touch(); flushSave(); filesDelete(); paint(); },
    });
  }
  S.paintFiles = () => { if (body.isConnected) paint(); else S.paintFiles = null; };
  paint();
  filesRefresh();
  if (fsc.images && !S.builtin) builtinRefresh();   // its line needs the built-in models' state (onBuiltin paints it)
  // No preview and no inspector: the controls are one list in the middle of the page, as Backup's
  return { cls: '', canvas: h('div.col.center', h('section.lg.fs-list', { 'aria-label': 'File search' }, onRow, imgRow, prevRow, body, battery), foldSec, skipSec), root: 'fs-card' };
}

const PANEL_TEXT_SIZES = [['s', 'Small', 11], ['m', 'Medium', 13], ['l', 'Large', 15.5], ['xl', 'Extra large', 18]];
function titleDefault(d) {
  return (d && d.panel && typeof d.panel.titlePrompt === 'string' && d.panel.titlePrompt) || FALLBACK_DEFAULTS.panel.titlePrompt;
}

/* Where I left it as a choice card's art: the panel moved off to where it was left (Chat panel and Notes) */
const LAST_ART = '<svg class="art" viewBox="0 0 160 100" aria-hidden="true"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" fill-opacity=".07" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="30" y="26" width="44" height="50" rx="9" fill="currentColor" fill-opacity=".3"/><rect x="37" y="36" width="28" height="5" rx="2.5" fill="currentColor" fill-opacity=".75"/><rect x="37" y="47" width="20" height="5" rx="2.5" fill="currentColor" fill-opacity=".5"/><rect x="81" y="27" width="42" height="48" rx="8" fill="none" stroke="currentColor" stroke-opacity=".42" stroke-width="1.5" stroke-dasharray="4 3"/></svg>';
/* The faked desktop under a preview panel (Chat panel, Notes): a document with a highlight, a window behind it, the cursor */
function previewDesk() {
  const doc = h('div.tp-doc.ap-doc', h('div.tp-tb', h('i'), h('i'), h('i')),
    h('div.ap-tx', 'Notes from Monday', h('br'), 'The release slipped a week because the build was flaky. ', h('mark', 'An idempotent operation gives the same result no matter how many times you run it.'),
      ' We should write that down before the next review and send it round.'));
  const win = h('div.fp-doc2.ap-win', h('div.tp-tb', h('i'), h('i'), h('i')), h('div.tp-lines', h('i'), h('i'), h('i'), h('i'), h('i')));
  return [doc, win, h('span.ap-cur', libIcon('cursor-pointer', 18))];
}
/* The answer panel on a desktop, as the settings below set it: where it sits (data-mode), light or dark, the text size and
   what it shows (data-view). The same Quick Search panel as the Theme page's, in the theme's glass (ringGlass). */
function answerPreview() {
  const panel = qsPanel();
  panel.classList.add('gl');
  return h('div.ap-prev', { 'aria-hidden': 'true' }, ...previewDesk(), panel, previewChip());
}
/* panel.font's choices (op fonts, fonts.rs): the answer page's own faces, then the installed families (sorted, the
   bundled ones left out); null until the list came. A saved font in neither shows as Geist (the setting stays until a pick) */
const ANSWER_FONTS = ['Geist', 'Source Serif 4'];
let fontLists = null, fontsWait = [];
function gotFonts(m) {
  const names = a => (Array.isArray(a) ? a.map(fontName).filter(Boolean) : []);
  if (m.ok !== false) {
    const bundled = names(m.bundled).length ? names(m.bundled) : ANSWER_FONTS;
    fontLists = { bundled, system: names(m.system).filter(f => !bundled.includes(f)) };
  }
  const fns = fontsWait; fontsWait = []; fns.forEach(f => f());
}
const shownFont = f => (!fontLists || fontLists.bundled.includes(f) || fontLists.system.includes(f) ? f : 'Geist');
// each row's name in its own face; before the list comes, the bundled ones and the saved one
function fontGroups(saved) {
  const row = f => ({ value: f, label: f, font: cssFamily(f) + ', var(--font)' });
  const bundled = fontLists ? fontLists.bundled : ANSWER_FONTS;
  const system = fontLists ? fontLists.system : bundled.includes(saved) ? [] : [saved];
  return [{ items: bundled.map(row) }, ...(system.length ? [{ items: system.map(row) }] : [])];
}
const syncAnswerPreview = (el, pn) => {
  if (!el) return;
  const font = shownFont(pn.font);
  if (font === 'Geist') el.style.removeProperty('--answer-font'); else el.style.setProperty('--answer-font', cssFamily(font) + ', var(--font)');
  const light = S.look ? S.look.light : pn.theme === 'light';
  Object.assign(el.dataset, { mode: pn.mode, theme: light ? 'light' : 'dark', size: pn.textSize, view: pn.view, favicons: pn.favicons ? 'on' : 'off' });
  ringGlass(el, light);
  if (el.classList.contains('ou') !== pn.openui) { el.querySelector('.qs-body').replaceWith(qsBody(pn.openui)); el.classList.toggle('ou', pn.openui); }
};

/* A choice card's face: its label, then its art */
const artCard = (label, svg) => [h('b', label), h('span', { html: svg })];
function answerPage() {
  const pn = S.settings.panel;
  const prev = answerPreview();
  const sync = () => syncAnswerPreview(prev, pn);
  const art = {
    last: LAST_ART,
    right: '<svg class="art" viewBox="0 0 160 100" aria-hidden="true"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" fill-opacity=".07" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="104" y="6" width="50" height="88" rx="9" fill="currentColor" fill-opacity=".3"/><rect x="112" y="20" width="34" height="5" rx="2.5" fill="currentColor" fill-opacity=".75"/><rect x="112" y="32" width="28" height="5" rx="2.5" fill="currentColor" fill-opacity=".5"/><rect x="112" y="44" width="31" height="5" rx="2.5" fill="currentColor" fill-opacity=".5"/></svg>',
    cursor: '<svg class="art" viewBox="0 0 160 100" aria-hidden="true"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" fill-opacity=".07" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="82" y="40" width="48" height="36" rx="9" fill="currentColor" fill-opacity=".3"/><rect x="89" y="50" width="30" height="5" rx="2.5" fill="currentColor" fill-opacity=".75"/><rect x="89" y="61" width="22" height="5" rx="2.5" fill="currentColor" fill-opacity=".5"/><path d="M52 30v32l8-7 5 12 6-3-5-11h11z" fill="currentColor"/></svg>',
    minimal: '<svg class="art" viewBox="0 0 160 100" aria-hidden="true"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" fill-opacity=".07" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="100" y="14" width="42" height="9" rx="4.5" fill="currentColor" fill-opacity=".3"/><rect x="18" y="34" width="124" height="4.5" rx="2.25" fill="currentColor" fill-opacity=".6"/><rect x="18" y="43" width="110" height="4.5" rx="2.25" fill="currentColor" fill-opacity=".6"/><rect x="18" y="52" width="92" height="4.5" rx="2.25" fill="currentColor" fill-opacity=".6"/><rect x="18" y="78" width="124" height="10" rx="5" fill="currentColor" fill-opacity=".1" stroke="currentColor" stroke-opacity=".3"/></svg>',
    simple: '<svg class="art" viewBox="0 0 160 100" aria-hidden="true"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" fill-opacity=".07" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="100" y="14" width="42" height="9" rx="4.5" fill="currentColor" fill-opacity=".3"/><circle cx="22" cy="34" r="4" fill="currentColor" fill-opacity=".4"/><rect x="30" y="32" width="26" height="4" rx="2" fill="currentColor" fill-opacity=".45"/><rect x="18" y="43" width="124" height="4.5" rx="2.25" fill="currentColor" fill-opacity=".6"/><rect x="18" y="51" width="104" height="4.5" rx="2.25" fill="currentColor" fill-opacity=".6"/><circle cx="21" cy="72" r="3.5" fill="currentColor" fill-opacity=".3"/><circle cx="27" cy="72" r="3.5" fill="currentColor" fill-opacity=".3"/><circle cx="33" cy="72" r="3.5" fill="currentColor" fill-opacity=".3"/><rect x="41" y="70" width="24" height="4" rx="2" fill="currentColor" fill-opacity=".25"/><rect x="18" y="80" width="124" height="10" rx="5" fill="currentColor" fill-opacity=".1" stroke="currentColor" stroke-opacity=".3"/></svg>',
    advanced: '<svg class="art" viewBox="0 0 160 100" aria-hidden="true"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" fill-opacity=".07" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="100" y="14" width="42" height="9" rx="4.5" fill="currentColor" fill-opacity=".3"/><circle cx="22" cy="34" r="4" fill="currentColor" fill-opacity=".4"/><rect x="30" y="32" width="26" height="4" rx="2" fill="currentColor" fill-opacity=".45"/><rect x="18" y="43" width="124" height="4.5" rx="2.25" fill="currentColor" fill-opacity=".6"/><rect x="18" y="51" width="104" height="4.5" rx="2.25" fill="currentColor" fill-opacity=".6"/><circle cx="21" cy="72" r="3.5" fill="currentColor" fill-opacity=".3"/><circle cx="27" cy="72" r="3.5" fill="currentColor" fill-opacity=".3"/><circle cx="33" cy="72" r="3.5" fill="currentColor" fill-opacity=".3"/><rect x="41" y="70" width="24" height="4" rx="2" fill="currentColor" fill-opacity=".25"/><rect x="71" y="70" width="22" height="4" rx="2" fill="currentColor" fill-opacity=".18"/><rect x="18" y="80" width="124" height="10" rx="5" fill="currentColor" fill-opacity=".1" stroke="currentColor" stroke-opacity=".3"/></svg>',
    system: '<svg class="art on-dark" viewBox="0 0 160 100" aria-hidden="true"><defs><clipPath id="artHalf"><rect x="80" y="0" width="80" height="100"/></clipPath></defs><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" fill-opacity=".07" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="18" y="22" width="40" height="5" rx="2.5" fill="currentColor" fill-opacity=".9"/><rect x="18" y="38" width="124" height="5" rx="2.5" fill="currentColor" fill-opacity=".6"/><rect x="18" y="49" width="108" height="5" rx="2.5" fill="currentColor" fill-opacity=".6"/><rect x="18" y="60" width="92" height="5" rx="2.5" fill="currentColor" fill-opacity=".6"/><g clip-path="url(#artHalf)"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="18" y="22" width="40" height="5" rx="2.5" class="a-ink" fill-opacity=".9"/><rect x="18" y="38" width="124" height="5" rx="2.5" class="a-ink" fill-opacity=".55"/><rect x="18" y="49" width="108" height="5" rx="2.5" class="a-ink" fill-opacity=".55"/><rect x="18" y="60" width="92" height="5" rx="2.5" class="a-ink" fill-opacity=".55"/></g></svg>',
    light: '<svg class="art on-dark" viewBox="0 0 160 100" aria-hidden="true"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="18" y="22" width="40" height="5" rx="2.5" class="a-ink" fill-opacity=".9"/><rect x="18" y="38" width="124" height="5" rx="2.5" class="a-ink" fill-opacity=".55"/><rect x="18" y="49" width="108" height="5" rx="2.5" class="a-ink" fill-opacity=".55"/><rect x="18" y="60" width="92" height="5" rx="2.5" class="a-ink" fill-opacity=".55"/></svg>',
    dark: '<svg class="art on-dark" viewBox="0 0 160 100" aria-hidden="true"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" fill-opacity=".07" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="18" y="22" width="40" height="5" rx="2.5" fill="currentColor" fill-opacity=".9"/><rect x="18" y="38" width="124" height="5" rx="2.5" fill="currentColor" fill-opacity=".6"/><rect x="18" y="49" width="108" height="5" rx="2.5" fill="currentColor" fill-opacity=".6"/><rect x="18" y="60" width="92" height="5" rx="2.5" fill="currentColor" fill-opacity=".6"/></svg>',
  };
  const card = artCard;
  const mode = radios({
    label: 'Where answers appear', wrapCls: 'mode-row three', btnCls: 'mode-card', value: pn.mode,
    options: [{ value: 'last', content: card('Where I left it', art.last) }, { value: 'right', content: card('Right edge', art.right) }, { value: 'cursor', content: card('At the cursor', art.cursor) }],
    onChange: v => { pn.mode = v; paintMon(); touch(); sync(); },
  });
  const theme = radios({
    label: 'Light or dark', wrapCls: 'mode-row three', btnCls: 'mode-card', value: pn.theme,
    options: [{ value: 'system', content: card('System', art.system) }, { value: 'light', content: card('Light', art.light) }, { value: 'dark', content: card('Dark', art.dark) }],
    onChange: v => { pn.theme = v; touch(); sync(); },
  });
  if (S.look) fixed(theme);
  const view = radios({
    label: 'What the panel shows', wrapCls: 'mode-row three', btnCls: 'mode-card', value: pn.view,
    options: [{ value: 'minimal', content: card('Just the answer', art.minimal) }, { value: 'simple', content: card('With the model', art.simple) },
      { value: 'advanced', content: card('Full details', art.advanced) }],
    onChange: v => { pn.view = v; touch(); sync(); },
  });
  // Text size of the answer page (panel.textSize); each "A" is drawn at its size
  const textSize = segmented({
    label: 'Text size', value: pn.textSize,
    options: PANEL_TEXT_SIZES.map(([value]) => ({ value, label: 'A' })),
    onChange: v => { pn.textSize = v; touch(); sync(); },
  });
  textSize.querySelectorAll('.seg-b').forEach((b, i) => {
    const [, name, px] = PANEL_TEXT_SIZES[i];
    b.setAttribute('aria-label', name); b.title = name; b.style.fontSize = px + 'px'; b.style.minWidth = '32px';
  });
  // panel.font: the answers' typeface; the list is asked for on open (op fonts)
  const font = dropdown({ labelledby: 'fontLbl', cls: 'inline', search: true, value: shownFont(pn.font), groups: () => fontGroups(pn.font),
    onOpen: refill => { fontsWait.push(() => { font.setValue(shownFont(pn.font)); sync(); refill(); }); host.post({ op: 'fonts' }); },
    onChange: v => { pn.font = v; touch(); sync(); } });
  // The screen the panel opens on (right edge only): the one with the cursor, or one of them by name
  const monHost = h('div.mon-host');
  function paintMon() {
    if (pn.mode !== 'right') { setKids(monHost); return; }
    const items = [{ value: '', label: 'Where my cursor is' }, ...S.monitors.map(m => ({ value: m.name, label: String(m.label).split(' · ')[0], sub: String(m.label).split(' · ').slice(1).join(' · ') }))];
    if (pn.monitor && !S.monitors.some(m => m.name === pn.monitor)) items.push({ value: pn.monitor, label: 'Saved screen', sub: 'Not connected right now' });
    setKids(monHost, h('div.lrow.fade-in', h('label.nm#monLbl', 'Screen'), h('span.r', dropdown({ labelledby: 'monLbl', value: pn.monitor, cls: 'inline', items: () => items, onChange: v => { pn.monitor = v; touch(); } }))));
  }
  paintMon();
  sync();
  const keep = dropdown({ labelledby: 'keepLbl', value: pn.keepDays, cls: 'inline',
    items: () => [[30, '30 days'], [90, '90 days'], [365, '1 year'], [0, 'Forever']].concat([30, 90, 365, 0].includes(pn.keepDays) ? [] : [[pn.keepDays, pn.keepDays + ' days']])
      .map(([value, label]) => ({ value, label })),
    onChange: v => { pn.keepDays = v; touch(); } });
  // panel.continueMin: how recent a conversation a new question may continue (session.rs window)
  const cont = dropdown({ labelledby: 'contLbl', value: pn.continueMin, cls: 'inline',
    items: () => [[15, '15 minutes'], [60, '1 hour'], [240, '4 hours'], [1440, '1 day']].map(([value, label]) => ({ value, label })),
    onChange: v => { pn.continueMin = v; touch(); } });
  // panel.pinned: the pin in the panel's corner. Off, a click elsewhere closes the panel once it was clicked in
  const pin = toggle({ labelledby: 'pinLbl', checked: pn.pinned, onChange: v => { pn.pinned = v; touch(); },
    help: 'The panel stays open when you click elsewhere. The pin in the panel switches it too.' });
  // panel.openui: answers asked for as OpenUI (cards, tables, charts) and drawn so; new chats only
  const rich = toggle({ labelledby: 'richLbl', checked: pn.openui, onChange: v => { pn.openui = v; touch(); sync(); },
    help: 'New answers can show tables, charts, tabs, steps and cards instead of plain text, when they fit the answer. Each question sends about 2,500 more tokens to the model, so answers cost a little more.' });
  // panel.favicons: the sources' site icons, from Google's favicon service (qs-page.js fav); off, their first letters
  const favs = toggle({ labelledby: 'favLbl', checked: pn.favicons, onChange: v => { pn.favicons = v; touch(); sync(); },
    help: 'Each source shows its site’s icon, loaded from Google. Off, sources show their first letter and Google isn’t asked.' });
  // panel.keepReady: the panel's WebView stays made while it's closed (answer.rs set_keep_ready)
  const ready = toggle({ labelledby: 'readyLbl', checked: pn.keepReady, onChange: v => { pn.keepReady = v; touch(); },
    help: 'The chat panel opens faster and uses about 100 MB of memory.' });
  return { cls: '.pv-desk', canvas: prev,
    insp: h('aside.insp', { 'aria-label': 'Chat panel settings' },
      h('section.grp', h('h3.gh', 'Where answers appear'), mode),
      h('div.lg', monHost, h('div.lrow', h('label.nm', 'Text size'), h('span.r', textSize)),
        h('div.lrow', h('label.nm#fontLbl', 'Font'), helpTip('The typeface answers are written in. Buttons and labels keep Rondell’s font.', true), h('span.r', font)), h('div.lrow', h('label.nm#keepLbl', 'Keep answers'), h('span.r', keep)),
        h('div.lrow', h('label.nm#contLbl', 'Continue chats'), helpTip('A new question can continue a chat you had within this time, when it follows on from it.', true), h('span.r', cont)),
        h('div.lrow', h('label.nm#pinLbl', 'Pinned'), h('span.r', pin)),
        h('div.lrow', h('label.nm#richLbl', 'Intelligent UI'), h('span.r', rich)),
        h('div.lrow', h('label.nm#favLbl', 'Source icons'), h('span.r', favs)),
        h('div.lrow', h('label.nm#readyLbl', 'Keep ready'), h('span.r', ready))),
      h('section.grp', h('h3.gh', 'Light or dark'), theme),
      h('section.grp', h('h3.gh', 'What the panel shows'), view)) };
}

/* Settings → Notes: where the notes panel opens (notes.place: where it was left, or just right-below the cursor; the
   sticky note always opens by the cursor) and its pin (notes.pinned). The canvas shows the panel on the Chat panel's
   desktop, in the theme's glass: its note list and the open note. */
const NOTES_CURSOR_ART = '<svg class="art" viewBox="0 0 160 100" aria-hidden="true"><rect x="6" y="6" width="148" height="88" rx="9" fill="currentColor" fill-opacity=".07" stroke="currentColor" stroke-opacity=".42" stroke-width="2"/><rect x="66" y="38" width="46" height="46" rx="9" fill="currentColor" fill-opacity=".3"/><rect x="73" y="48" width="28" height="5" rx="2.5" fill="currentColor" fill-opacity=".75"/><rect x="73" y="59" width="20" height="5" rx="2.5" fill="currentColor" fill-opacity=".5"/><path d="M50 20v32l8-7 5 12 6-3-5-11h11z" fill="currentColor"/></svg>';
/* The notes panel as the note window draws it (notes.html in panel mode; notes.js renderList and render), its classes
   and structure, a short note open, in the theme's glass (.gl). Inert: a picture, never focused. Notes and Theme show it */
function notesPanel() {
  const note = ['Ideen fürs Wochenende', 'Radtour um den See, danach Picknick', 'Купить хлеб и молоко', '金曜日までに見積もりを送る'];
  const row = (t, on) => h('button.nrow', { type: 'button', 'aria-current': on ? 'true' : null }, h('span', t));
  return h('div.np-panel.gl.mode-panel', { inert: true },
    h('div.note-app',   // (the page's main#app: a div here, Settings has its own main)
      h('nav.list', h('button.nrow.add', { type: 'button' }, libIcon('plus', 16), h('span', 'New note')),
        row(note[0], true), row('Купить гречку и молоко'), row('見積もりを金曜日までに'), row('Dentist Fri 14:30')),
      h('div.vline'),
      h('div.pane', h('div.ed', note.map(t => h('div', t))),
        h('button.icon-btn.sm.pin', { type: 'button', 'aria-label': 'Pin', 'aria-pressed': 'false' }, libIcon('pin-slash', 16)),
        h('button.icon-btn.sm.x', { type: 'button', 'aria-label': 'Close' }, libIcon('xmark', 16)))));
}
function notesPreview() {
  return h('div.ap-prev.np-prev', { 'aria-hidden': 'true' }, ...previewDesk(), notesPanel(), previewChip());
}
function notesPage() {
  const nt = S.settings.notes;
  const prev = notesPreview();
  const sync = () => { prev.dataset.place = nt.place; ringGlass(prev); };
  const place = radios({
    label: 'Where the notes panel appears', wrapCls: 'mode-row', btnCls: 'mode-card', value: nt.place,
    options: [{ value: 'last', content: artCard('Where I left it', LAST_ART) }, { value: 'cursor', content: artCard('By the cursor', NOTES_CURSOR_ART) }],
    onChange: v => { nt.place = v; touch(); sync(); },
  });
  // notes.pinned: the pin in the panel. Pinned, a click elsewhere leaves the panel open (the sticky note still closes)
  const pin = toggle({ labelledby: 'notesPinLbl', checked: nt.pinned, help: 'The notes panel stays open when you click elsewhere.', onChange: v => { nt.pinned = v; touch(); } });
  sync();
  return { cls: '.pv-desk', canvas: prev,
    insp: h('aside.insp', { 'aria-label': 'Notes settings' },
      h('section.grp', h('h3.gh', 'Where the notes panel appears'), place),
      h('div.lg', h('div.lrow', h('label.nm#notesPinLbl', 'Pinned'), h('span.r', pin)))) };
}

/* Your languages' check list (settings.languages): the ones in use first (an order that stays while it's open), then the
   rest; the arrows move along it. System's inspector and Voice input's Languages popup show it; onChange after each pick */
function langsList(onChange) {
  const list = h('div.langs-list', { role: 'group', 'aria-label': 'Your languages' });
  const order = [...new Set([...userLangs(), ...Object.keys(LANGUAGES)])];
  list.paint = () => setKids(list, order.map(code => {
    const on = userLangs().includes(code);
    return h('button.opt', { type: 'button', role: 'menuitemcheckbox', 'aria-checked': String(on), 'data-code': code,
      onclick: () => {
        // a pick starts from the languages in use (Windows' until then); none left = Windows' again
        const cur = userLangs().filter(c => c !== code);
        S.settings.languages = on ? cur : [...cur, code];
        touch(); list.paint(); onChange();
        refocus(`.opt[data-code="${CSS.escape(code)}"]`, list);   // the repaint replaced the row that had focus
      } }, h('span.ck', ico('check', 15)), h('span.grow', langName(code)));
  }));
  list.addEventListener('keydown', e => {
    const rows = [...list.children], i = rows.indexOf(document.activeElement), k = e.key;
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(k)) return;
    e.preventDefault();
    rows[k === 'Home' ? 0 : k === 'End' ? rows.length - 1 : Math.max(0, Math.min(rows.length - 1, i + (k === 'ArrowDown' ? 1 : -1)))].focus();
  });
  list.paint();
  return list;
}

/* Settings → System: a list on the canvas (Start with Windows, Your languages with what they are now, Excluded apps, Step
   aside in full screen, Keep result on clipboard, Appearance, Messages stay, Reduce motion, Done sound, Error sound); the languages are checked in the inspector
   (langsList) */
function systemPage() {
  const sw = toggle({ checked: S.settings.startup, onChange: v => { S.settings.startup = v; touch(); }, labelledby: 'startLbl',
    help: 'Starts Rondell when you sign in to Windows.' });
  const keepSw = toggle({ checked: S.settings.keepPasted, onChange: v => { S.settings.keepPasted = v; touch(); }, labelledby: 'keepClipLbl',
    help: 'After pasting, the result stays on the clipboard instead of what you had copied.' });
  const asideSw = toggle({ checked: S.settings.fullScreenAside, onChange: v => { S.settings.fullScreenAside = v; touch(); }, labelledby: 'asideLbl',
    help: 'While a game or other full-screen app is in front, Rondell’s keys, gestures and rings leave it alone.' });
  const calmSw = toggle({ checked: S.settings.reduceMotion, onChange: v => { S.settings.reduceMotion = v; touch(); }, labelledby: 'calmLbl',
    help: 'Turns off movement in rings, panels and Settings.' });
  // noticeMs: Short, Normal (the stock 1100) or Long (NOTICE_MS)
  const notice = segmented({ label: 'Messages stay', value: S.settings.noticeMs, onChange: v => { S.settings.noticeMs = v; touch(); },
    options: ['Short', 'Normal', 'Long'].map((label, i) => ({ label, value: NOTICE_MS[i] })) });
  // appearance: Settings' colours; System follows Windows' app mode
  const look = segmented({ label: 'Appearance', value: S.settings.appearance, onChange: v => { S.settings.appearance = v; applyAppearance(); touch(); },
    options: [['System', 'system'], ['Light', 'light'], ['Dark', 'dark']].map(([label, value]) => ({ label, value })) });
  if (S.look) fixed(look);
  // sounds.done / error (engine end_sound): played once as it's turned on (soundPlay with no volume: 50 %, as Rondell plays it)
  const soundRow = (k, icon, name, help) => {
    const lbl = nid('sw');
    const sw = toggle({ checked: S.settings.sounds[k], labelledby: lbl, help,
      onChange: v => { S.settings.sounds[k] = v; touch(); if (v) host.post({ op: 'soundPlay', sound: k }); } });
    return h('div.lrow', h('span.ico-c', libIcon(icon, 16)), h('span.nm', { id: lbl }, name), h('span.r', sw));
  };
  const summary = h('span.langs-b', { title: 'Text in any other is “in another language” in Rings.' + (S.light ? '' : ' Find files searches in each.') });
  const label = () => { summary.textContent = S.settings.languages.length ? trunc(langNames(), 40) : `${trunc(langNames(), 32)} · Windows`; };
  const list = langsList(label);
  label();
  // the inspector is the picked row's: Your languages, or the built-in models' folder (S.sysSel 'folder')
  const pick = k => { S.sysSel = k; paint(); };
  const row = h('button.lrow', { type: 'button', onclick: () => { pick('langs'); const f = $('.opt', list); if (f) f.focus(); } },
    h('span.ico-c', libIcon('translate', 16)), h('span.nm', 'Your languages'), h('span.r', summary, libIcon('nav-arrow-right', 14)));
  const langs = [h('section.grp', h('h3.gh', 'Your languages'), list),
    h('div.insp-foot', h('button.btn.ghost', { type: 'button', onclick: () => { S.settings.languages = []; touch(); list.paint(); label(); } }, 'Same as Windows'))];
  const insp = h('aside.insp'), models = h('div.lg.sys-card.sys-models');
  // builtin.unload: how soon idle built-in models leave memory (server.rs idle_after)
  const unload = h('div.lrow', h('span.ico-c', libIcon('cpu', 16)),
    h('span.nm#unloadLbl', 'Free memory'), helpTip('How soon idle built-in models leave memory; their next use then takes a moment longer.', true),
    h('span.r', dropdown({ labelledby: 'unloadLbl', value: S.settings.builtin.unload, onChange: v => { S.settings.builtin.unload = v; touch(); },
      items: () => [['soon', 'Sooner'], ['normal', 'Normal'], ['late', 'Later']].map(([value, label]) => ({ value, label })) })));
  const paintModels = () => paintSysModels(models, S.sysSel === 'folder', () => pick('folder'), unload);
  function paint() {
    // no folder row (the catalog couldn't be read): Your languages
    const folder = S.sysSel === 'folder' && !(S.builtin && !S.builtin.ok), fr = $('.folder-row', models);
    row.classList.toggle('sel', !folder);
    if (fr) fr.classList.toggle('sel', folder);
    insp.setAttribute('aria-label', folder ? 'Models folder' : 'Your languages');
    setKids(insp, folder ? (S.builtin && S.builtin.ok ? folderInsp(S.builtin) : null) : langs);
  }
  // builtinStatus repaints the rows, and the folder's pane if it was picked before the status came
  S.paintSysModels = () => {
    if (!models.isConnected) { S.paintSysModels = null; return; }
    paintModels();
    if (S.sysSel === 'folder' && !insp.firstChild) paint();
  };
  paintModels();
  paint();
  builtinRefresh();
  return { cls: '', canvas: h('div.col', h('div.lg.sys-card',
      h('div.lrow', h('span.ico-c', libIcon('system-shut', 16)), h('span.nm#startLbl', 'Start with Windows'), h('span.r', sw)), row,
      h('div.lrow', h('span.ico-c', libIcon('prohibition', 16)), h('span.nm', 'Excluded apps'), h('span.r', appsButton(S.settings, () => touch(), EXCLUDED, true))),
      h('div.lrow', h('span.ico-c', libIcon('gamepad', 16)), h('span.nm#asideLbl', 'Step aside in full screen'), h('span.r', asideSw)),
      h('div.lrow', h('span.ico-c', libIcon('paste-clipboard', 16)), h('span.nm#keepClipLbl', 'Keep result on clipboard'), h('span.r', keepSw)),
      h('div.lrow', h('span.ico-c', libIcon('half-moon', 16)), h('span.nm', 'Appearance'), h('span.r', look)),
      h('div.lrow', h('span.ico-c', libIcon('app-notification', 16)),
        h('span.nm', 'Messages stay'), helpTip('How long messages from Rondell stay on screen.', true), h('span.r', notice)),
      h('div.lrow', h('span.ico-c', libIcon('accessibility', 16)), h('span.nm#calmLbl', 'Reduce motion'), h('span.r', calmSw)),
      soundRow('done', 'check-circle', 'Done sound', 'Plays a short sound when a pill finishes without an error.'),
      soundRow('error', 'warning-circle', 'Error sound', 'Plays a short sound when a pill stops with an error.'),
      h('button.lrow.wl-again', { type: 'button', onclick: openWelcome }, h('span.ico-c', libIcon('compass', 16)), h('span.nm', 'Welcome'), h('span.r', libIcon('nav-arrow-right', 14)))),
    h('section', h('h3.gh', 'Built-in models'), models)), insp };
}

/* Backup → Chats: ChatGPT, Claude and Gemini exports into the answer history (Rondell's core/answers/import.rs). The
   host's Open dialog picks the file (chatsPick), a worker imports it: chatsProgress as it goes, then chatsImported. */
const chats = { busy: false, line: '', tone: '' };   // kept while the page repaints; tone: the result line's ink (busy, ok, bad)
const chatsCls = () => 'test-res' + (chats.tone ? ' ' + chats.tone : '');
function paintChats() {
  const line = $('#chatsLine'), btn = $('#chatsBtn');
  if (line) { line.textContent = chats.line; line.className = chatsCls(); }
  if (btn) btn.disabled = chats.busy;
}
function onChatsPick(m) {
  if (!m.path || chats.busy) return;   // cancelled
  Object.assign(chats, { busy: true, line: 'Importing…', tone: 'busy' });
  paintChats();
  host.post({ op: 'chatsImport', path: m.path });
}
function onChatsProgress(m) {
  if (!chats.busy) return;
  chats.line = `Importing… ${(m.n || 0).toLocaleString('en-US')}`;
  paintChats();
}
function onChatsImported(m) {
  const n = (m.added || 0) + (m.updated || 0);
  chats.busy = false;
  // imported: ok ink; a failure: danger ink; nothing new (already imported, none found): plain
  chats.tone = m.ok === false ? 'bad' : n ? 'ok' : '';
  chats.line = m.ok === false ? m.error || 'Couldn’t import'
    : n ? `${n.toLocaleString('en-US')} ${n === 1 ? 'chat' : 'chats'} imported${m.cut ? ', the rest couldn’t be read' : ''}`
    : m.same ? 'Already imported' : 'No chats found';
  paintChats();
}

/* Settings → Backup: the settings file, chats from elsewhere and Reset, one list in the middle of the page, no inspector */
function backupPage() {
  return { cls: '', canvas: h('div.col.center', h('div.lg.sys-card',
    h('div.lrow', { title: 'API keys are left out.' }, h('span.ico-c', libIcon('page', 16)), h('span.nm', 'Settings file'),
      h('span.r', h('button.btn.sm', { type: 'button', onclick: exportSettings }, ico('download', 14), 'Export…'),
        h('button.btn.sm', { type: 'button', onclick: () => host.post({ op: 'import' }) }, ico('upload', 14), 'Import…'))),
    h('div.lrow', { title: 'ChatGPT, Claude or Gemini (Google Takeout) export: .zip, .json or .html. Stays on this PC.' }, h('span.ico-c', libIcon('multi-bubble', 16)), h('span.nm', 'Chats'),
      h('span.r', h('span#chatsLine', { class: chatsCls(), 'aria-live': 'polite' }, chats.line),
        h('button.btn.sm#chatsBtn', { type: 'button', disabled: chats.busy, onclick: () => { if (!chats.busy) host.post({ op: 'chatsPick' }); } }, ico('upload', 14), 'Import chats…'))),
    h('div.lrow', { title: 'Rings, models, hotkeys and panel back to how they came. Keys stay.' }, h('span.ico-c', libIcon('restart', 16)), h('span.nm', 'Reset'),
      h('span.r', h('button.btn.sm.danger.nav-reset', { type: 'button', onclick: resetDefaults }, ico('reset', 14), 'Reset to defaults'))))) };
}

function renderSettings(root) {
  const id = sectionOf().id;
  const pg = { answer: answerPage, notes: notesPage, theme: themePage, files: filesPage, media: mediaPage, system: systemPage, backup: backupPage, about: aboutPage }[id]();
  workbench(root, { title: sectionOf().label, ...pg });
}

/* The Jev checks the examples build */
const JEV_SCAM = { question: 'Is this message a scam or a phishing attempt?', sure: 0.8,
  criteria: { true: 'It tries to trick the reader into paying, sharing details or clicking a link under false pretenses.', false: 'An ordinary message, even if it asks for something.' } };
const JEV_FALSE = { question: 'The text contains false or misleading factual statements.', sure: 0.8,
  criteria: { false: 'Every factual claim is correct, or the text makes no factual claims.' } };

/* Older settings kept Jev checks in a list of their own: their questions move into the pills that ran them, and
   hotkey checks that opened a ring become ring rules. The instant yes/no answers (jev.beforeAi, an answer step's jev)
   become a Jev step in mode "answer" before the answer step; nothing about Jev stays global. Rondell's store.rs
   migrate_jev does the same in memory. True when something changed (it's saved then). */
function migrateJev(s) {
  const src = s.jev && typeof s.jev === 'object' ? s.jev : {};
  const old = Array.isArray(src.checks) ? src.checks : null;
  const gate = old && old.find(c => c.trigger === 'beforeAi' && c.flow && c.flow[0] && c.flow[0].type === 'gate');
  const sure = +src.sure || (gate && gate.flow[0].sure) || 0.9;
  let changed = 'jev' in s;
  delete s.jev;
  if (old) { migrateJevChecks(s, old); changed = true; }
  // instant yes/no ran before the first answer step of a prompt pill: its jev "on", or beforeAi unless "off"
  for (const rg of s.rings) for (const p of rg.pills) {
    const at = p.input === 'prompt' && firstAnswer(p.steps);
    if (at && (at.list[at.i].jev === 'on' || (at.list[at.i].jev !== 'off' && src.beforeAi))) {
      at.list.splice(at.i, 0, { type: 'jev', mode: 'answer', sure, yes: 'show-stop', no: 'continue' });
      changed = true;
    }
    for (const st of pillSteps(p)) if (isPanelAi(st) && 'jev' in st) { delete st.jev; changed = true; }
  }
  return changed;
}
/* The first answer step (an Ask AI shown in the chat panel) in pillSteps order, as {list, i} */
function firstAnswer(list, depth = 1) {
  for (let i = 0; i < (list || []).length; i++) {
    if (isPanelAi(list[i])) return { list, i };
    if (hasLanes(list[i], depth)) for (const [, k] of LANES) { const r = firstAnswer(list[i][k], depth + 1); if (r) return r; }
  }
  return null;
}
function migrateJevChecks(s, old) {
  const lane = l => {
    const t = (l || []).map(n => n.type);
    return t.includes('show') ? (t.includes('stop') ? 'show-stop' : 'show') : t.includes('stop') ? 'stop' : 'continue';
  };
  const ask = n => ({ question: n.question || '', sure: n.sure || 0.8, ...(n.criteria && (n.criteria.true || n.criteria.false) ? { criteria: n.criteria } : {}) });
  const first = id => { const c = old.find(x => x.id === id); return c && c.flow && c.flow[0]; };
  for (const rg of s.rings) for (const p of rg.pills) p.steps = p.steps.map(st => {
    if (st.type !== 'jev' || st.question != null || st.mode === 'answer' || st.mode === 'box') return st;
    const n = first(st.check);
    return n && n.type === 'ask' ? { type: 'jev', ...ask(n), yes: lane(n.lanes && n.lanes.yes), no: lane(n.lanes && n.lanes.no) }
      : { type: 'jev', question: '', sure: 0.8, yes: 'show', no: 'show' };
  });
  const front = [];
  for (const c of old) {
    const n = c.trigger === 'hotkey' && c.flow && c.flow[0];
    const to = n && n.type === 'ask' && ((n.lanes && n.lanes.yes) || []).find(x => x.type === 'ring');
    if (to) front.push(normRule({ when: 'jev', ...ask(n), ring: to.ring }));
  }
  s.rules.unshift(...front);
}
