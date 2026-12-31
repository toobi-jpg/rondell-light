// Settings' layout (docs/settings-window.md): the nav
// with the ring tree and the Settings sections, the top bar, the canvas and the 348 px inspector, the trigger sentence
// card, the Add pill | Edit ring tabs, and the pill editor's start card, on the mock host with data of its own.
// node tests/settings-pages.test.js [out dir]  (1360 x 881)
const path = require("path");
const fs = require("fs");
const { chromium } = require(process.env.PLAYWRIGHT || "playwright");
const { launch } = require("./lib/browser");
const { answerLeave, until, flushSave } = require("./lib/wait");
const { withPresets } = require("./lib/presets");
const { withOldRings } = require("./lib/stock-rings");
const out = process.argv[2] || path.join(__dirname, "out");
const root = path.join(__dirname, "..");
const page = "file://" + path.join(root, "settings", "index.html") + "#still=1";
const DEFAULTS = withOldRings(JSON.parse(fs.readFileSync(path.join(root, "Rondell.defaults.json"), "utf8")));
const clone = (o) => JSON.parse(JSON.stringify(o));
let n = 0;
const ok = (c, m) => { if (!c) { console.error("FAIL: " + m); process.exit(1); } n++; };

// the data: the Text ring with six pills, two keys, a gesture
const SLOTS = ["top", "top-right", "right", "bottom-right", "bottom", "bottom-left", "left", "top-left"];
const pts = (fr) => { const o = []; for (let i = 0; i < 64; i++) { const t = i / 63 * (fr.length - 1), a = Math.min(Math.floor(t), fr.length - 2), f = t - a; o.push([Math.round((fr[a][0] + (fr[a + 1][0] - fr[a][0]) * f) * 1000), Math.round((fr[a][1] + (fr[a + 1][1] - fr[a][1]) * f) * 1000)]); } return o; };
const GESTURES = {
  n: pts([[0.2, 0.9], [0.2, 0.1], [0.8, 0.9], [0.8, 0.1]]),
  circle: pts(Array.from({ length: 25 }, (_, i) => [0.5 + 0.4 * Math.sin(i / 24 * 6.28), 0.5 - 0.4 * Math.cos(i / 24 * 6.28)])),
  tick: pts([[0.1, 0.5], [0.4, 0.85], [0.9, 0.15]]),
};
const G = (k) => ({ points: GESTURES[k], ms: 900, margin: 20 });
function sample(edit) {
  const s = withPresets(clone(DEFAULTS));   // fast = Haiku, strong = Sonnet
  s.hotkeys = ["!Space"];
  s.models = [...s.models, { id: "gemini", name: "Gemini 3.5 Flash", provider: "google", model: "gemini-3.5-flash", effort: "medium", fallback: false },
    { id: "qwen", name: "Qwen3.5 2B", provider: "builtin", model: "qwen3.5-2b", effort: "low", fallback: false }];
  s.providers.google = { keySource: "env", env: "GEMINI_API_KEY", key: "" };
  const improve = s.rings[0].pills.find((p) => p.id === "sel_improve");
  const ai = (model, label) => ({ type: "ai", model, instruction: improve.steps[0].instruction, message: `${label}\n\n<text>\n{selection}\n</text>` });
  const paste = { type: "paste", text: "{result}" };
  const pills = [
    { id: "sel_improve", label: "Improve", steps: [improve.steps[0], { type: "jev", question: "Did the meaning change?", sure: 0.8, yes: "show-stop", no: "continue",
      yesSteps: [{ type: "answer", model: "fast", message: "{result}" }, { type: "transform", op: "replace", text: "{result}", find: "a", with: "b" }], noSteps: [paste] }] },
    { id: "sel_spelling", label: "Fix spelling", steps: [ai("fast", "Fix the spelling."), paste] },
    { id: "sel_translate", label: "Translate", steps: [ai("gemini", "Translate this into English."), paste] },
    { id: "sel_summarize", label: "Summarize", steps: [ai("fast", "Summarize this in one sentence."), paste] },
    { id: "sel_ask", label: "Ask AI", steps: [{ type: "answer", model: "gemini", message: "{selection}" }] },
    { id: "sel_shorter", label: "Make it shorter", steps: [ai("qwen", "Make this shorter."), paste] },
  ].map((p, i) => ({ icon: "auto", input: "none", hint: "", slot: SLOTS[i], ...p }));
  s.rings.find((r) => r.id === "text").pills = pills;
  s.theme.name = "liquid";
  if (edit) edit(s, pills);
  return s;
}

(async () => {
  fs.mkdirSync(out, { recursive: true });
  const browser = await launch(chromium, { fast: true });   // (nothing endless moves in these still pages: a frame as soon as the last is drawn)
  const errors = [];
  const open = async (edit, hash = "") => {
    const p = await browser.newPage({ viewport: { width: 1360, height: 881 } });
    await p.clock.install();   // time flows as usual; runFor steps the mock host's Try it (500 ms) at once
    p.on("pageerror", (e) => errors.push(e.message));
    await p.addInitScript((o) => { window.rondellMock = o; }, { settings: sample(edit), defaults: clone(DEFAULTS) });
    await p.goto(page + "&files=reading" + hash);   // the index row in the nav
    await p.waitForSelector(".nav-b");
    return p;
  };
  // Undo shows by the builder bar: one change to a ring (Hide while a ring is open, which nothing here draws)
  const warm = async (p) => {
    await p.click("#nav .nav-ring:has-text('Text')");
    await p.click(".pane-tabs .seg-b:has-text('Edit ring')");
    await p.click(".lk .switch-row:has-text('Hide while a ring is open') .switch");
    await p.click(".pane-tabs .seg-b:has-text('Add pill')");
    await p.waitForSelector(".undo-b:not([hidden])");
  };
  // (the host's "saved" reply is what the nav's Saved shows for 2 s: a picture takes it right then)
  const shot = async (p, name) => {
    await p.evaluate(() => window.settingsHost({ op: "saved", ok: true }));
    await p.screenshot({ path: path.join(out, `settings-pages-${name}.png`) });
  };
  const nav = async (p, t) => { await p.click(`#nav .nav-b:has-text('${t}')`); await answerLeave(p); };   // (warm's change is held: Save)
  const sec = async (p, t) => { await nav(p, "Settings"); await p.click(`#nav .nav-ring:has-text('${t}')`); };
  const box = (p, sel) => p.$eval(sel, (e) => { const r = e.getBoundingClientRect(); return { l: r.left, t: r.top, r: r.right, b: r.bottom, w: r.width, h: r.height }; });

  // 1. Rings: the nav's ring tree, the top bar, the trigger sentence card, the ring, the quick tap, the builder bar, the inspector's tabs
  let p = await open();
  await warm(p);
  await p.waitForSelector(".ring-stage .rpill");
  await p.hover(".rpill:has-text('Translate')");
  ok((await p.$$eval("#nav .nav-pin > .nav-b", (e) => e.map((x) => x.textContent.trim()))).join() === "Models,Shortcuts,Settings", "the nav's foot on Rings: Models, Shortcuts, Settings; no Rings row, the list is that page");
  ok((await p.$$eval("#nav .nav-rings .nav-ring, #nav .nav-rings .nav-new", (e) => e.map((x) => x.textContent.trim()))).join() === "File selected,Text selected,Nothing selected,Programs,New ring", "under Rings: its rings and New ring");
  ok((await p.getAttribute("#nav .nav-ring.on", "aria-current")) === "true" && (await p.textContent("#nav .nav-ring.on")) === "Text selected", "the shown ring is marked");
  const brand = await box(p, ".brand"), top = await box(p, ".rb-top");
  ok(brand.h === 36 && top.h === 44 && brand.t === (await box(p, ".side")).t + 14, "the brand row (36) tops the left pane, 14 px in; the title row is 44: " + JSON.stringify([brand, top]));
  // (the logo lockup at 24 px: the ring's box is the "o", 0.6175 em, turned 45°)
  const lock = await p.$eval(".brand", (e) => ({ svg: !!e.querySelector(":scope > svg.lockup[role=img][aria-label=Rondell]"), mark: !!e.querySelector(".mark, .title, h1"), text: e.textContent.trim(),
    ring: +e.querySelector(".lockup svg").getAttribute("height"), turn: e.querySelector(".lockup > g").getAttribute("transform"), h: e.querySelector(".lockup").getBoundingClientRect().height,
    w: e.querySelector(".lockup").getBoundingClientRect().width, saved: getComputedStyle(e.querySelector(".saved")).color }));
  ok(lock.svg && !lock.mark && !lock.text.includes("Settings") && Math.abs(lock.ring - 24 * 0.6175) < 0.1 && /^rotate\(45 /.test(lock.turn) && lock.h === 24 && lock.w > 72 && lock.saved === "rgb(143, 141, 137)",
    "the brand row is the logo lockup (24 px, the ring turned 45°), no mark tile or Settings title; Saved in t3: " + JSON.stringify(lock));
  // the inlined lockup is the generated asset's body (tools/brand.js rewrites the asset, not index.html)
  const asset = fs.readFileSync(path.join(root, "assets", "brand", "lockup-app.svg"), "utf8"), html = fs.readFileSync(path.join(root, "settings", "index.html"), "utf8");
  const at = html.indexOf('<svg class="lockup"'), inline = html.slice(html.indexOf(">", at) + 1, html.lastIndexOf("</svg>", html.indexOf('<svg class="brand-light"')));
  ok(at > 0 && inline.trim() === asset.slice(asset.indexOf(">") + 1, asset.lastIndexOf("</svg>")).trim(), "index.html's lockup matches assets/brand/lockup-app.svg (copy it again after node tools/brand.js)");
  ok((await box(p, ".side")).w === 196, "the nav is 196 px");
  // a parent folds its sub rings: its chevron (or Left / Right on its row); sub rings 14 px in at 13 px; New ring is the
  // add action after a hairline, its plus where the names start
  const PAR = "#nav .nav-par:has(.nav-ring:has(.nl:text-is('Nothing selected')))", navNames = () => p.$$eval("#nav .nav-ring", (e) => e.map((x) => x.textContent).join());
  const sub = await p.$eval("#nav .nav-ring:has(.nl:text-is('Programs'))", (e) => [e.classList.contains("sub"), getComputedStyle(e).fontSize, e.querySelector(".nl").getBoundingClientRect().left]);
  const nl0 = await p.$eval("#nav .nav-ring:has(.nl:text-is('Nothing selected')) .nl", (e) => e.getBoundingClientRect().left);
  ok(sub[0] && sub[1] === "13px" && sub[2] - nl0 === 14 && (await p.getAttribute(`${PAR} .nav-ring`, "aria-expanded")) === "true" && (await p.$$("#nav .nav-fold")).length === 1,
    "Programs is a sub ring, 14 px in at 13 px; only its parent has a chevron, open: " + JSON.stringify([sub, nl0]));
  await p.click(`${PAR} .nav-fold`);
  ok((await navNames()) === "File selected,Text selected,Nothing selected" && (await p.getAttribute(`${PAR} .nav-ring`, "aria-expanded")) === "false" && await p.$(`${PAR} .nav-fold.shut`), "its chevron folds Programs away");
  await p.focus(`${PAR} .nav-ring`);
  await p.keyboard.press("ArrowRight");
  ok((await navNames()).endsWith("Nothing selected,Programs") && (await p.evaluate(() => document.activeElement.textContent)) === "Nothing selected", "Right unfolds it, focus stays on the row");
  await p.keyboard.press("ArrowLeft");
  ok(!(await navNames()).includes("Programs"), "Left folds it");
  await p.keyboard.press("ArrowRight");
  const nw = await p.$eval("#nav .nav-new", (e) => [e.matches(".btn.ghost.sm") && e.previousElementSibling.matches(".nav-end") && e.textContent === "New ring", e.getBoundingClientRect().left - document.querySelector("#nav .nav-ring").getBoundingClientRect().left]);
  ok(nw[0] && Math.abs(nw[1]) < 1, "New ring: the add action after a hairline, its button flush with the ring rows: " + JSON.stringify(nw));
  const rows = await p.$$eval("#nav .nav-b, #nav .nav-ring", (e) => e.map((x) => {
    const i = x.querySelector(":scope > .i"), r = i && i.getBoundingClientRect();
    return [x.classList[0], x.getBoundingClientRect().height, getComputedStyle(x).borderRadius, i ? [r.width, r.height, getComputedStyle(i).boxShadow.includes("inset")] : null, x.querySelector("[class*=chev]") ? "chev" : ""];
  }));
  ok(rows.every(([c, hh, rad, i, ch]) => (c === "nav-b" ? i[0] === 14 && !i[2] : true) && hh === 34 && rad === "10px" && !ch),
    "nav rows and sub-items are 34, a page's icon flat at 14 px, radius 10, no chevrons: " + JSON.stringify(rows));
  const ind = await box(p, ".nav-ind"), onRow = await box(p, "#nav .nav-ring.on");
  ok(ind.t === onRow.t && ind.h === 34 && !(await p.$("#nav .nav-b[aria-current=page]")), "the highlight is on the shown ring; no page row is current on Rings");
  ok((await p.textContent(".rb-top .rb-title")) === "Text selected" && !(await p.$(".rb-top button")) && await p.isVisible("#closeBtn"), "the top bar: the ring's name and the window's ×");
  const insp = await box(p, ".rb > .insp"), cv = await box(p, ".rb-main");
  ok(insp.w === 348 && Math.abs(insp.t - top.b - 10) < 1 && Math.abs(insp.l - cv.r - 10) < 1, "the inspector is 348 px wide, 10 px under the title row and right of the canvas: " + JSON.stringify([insp, cv]));
  ok((await p.$$eval(".pane-tabs .seg-b", (e) => e.map((x) => x.textContent))).join() === "Add pill,Edit ring", "the inspector's tabs: Add pill | Edit ring");
  const sent = await p.$eval(".when", (e) => e.querySelector(".when-t").textContent + " :: " + [...e.querySelectorAll(".when-k")].map((k) => k.tagName + " " + k.textContent).join(" | "));
  ok(sent === "Opens when any text :: SPAN Alt+Space | SPAN ", "the trigger is one sentence, the global key and gesture at its end as read-only caps: " + sent);
  ok(!(await p.$(".when .eyebrow, .when h3, .when > .i")), "no eyebrow, no icon tile in the sentence card");
  ok((await p.$$eval(".when button, .when input, .when .dd, .when .apps-b, .when .gest-b", (e) => e.map((x) => x.className))).join() === "btn when-edit" && (await p.getAttribute(".when-edit", "aria-expanded")) === "false",
    "the row is read-only: one button, Edit; no chips or + Gesture in it");
  await p.click(".when-edit");
  ok(await p.isVisible(".when-pane .when-kind") && await p.isVisible(".when-pane .apps-b") && await p.isVisible(".when-pane .keychip.shared") && await p.isVisible(".when-pane .gest-b")
    && (await p.getAttribute(".when-edit", "aria-expanded")) === "true", "its controls are in the pane: what, which app, the keys and + Gesture; Edit shows it is open");
  await p.keyboard.press("Escape");
  ok(!(await p.$(".when-pane")) && (await p.getAttribute(".when-edit", "aria-expanded")) === "false", "Escape closes the pane");
  // A 58 px row across the centre column (radius 20, --s1, the --hair rim) whose text and caps read as one sentence
  // in order, on one line
  const card = () => p.$eval(".when", (e) => {
    const c = getComputedStyle(e), sb = e.querySelector(".when-s"), t = e.querySelector(".when-t").getBoundingClientRect(), k = e.querySelector(".when-k").getBoundingClientRect();
    return { h: e.getBoundingClientRect().height, w: e.getBoundingClientRect().width, room: document.querySelector(".rb-main").getBoundingClientRect().width, rad: c.borderRadius, pad: c.padding, bg: c.backgroundColor, rim: c.boxShadow,
      oneLine: Math.abs((t.top + t.bottom) / 2 - (k.top + k.bottom) / 2) < 1, keyGap: Math.round(k.top - t.bottom), textH: t.height, keyH: k.height, words: sb.textContent };
  });
  let tc = await card();
  ok(tc.rad === "20px" && tc.pad === "0px 14px 0px 16px" && tc.bg === "rgba(255, 255, 255, 0.05)" && /0px 0px 0px 0\.5px inset/.test(tc.rim), "the trigger row: radius 20, --s1, a hairline rim, padded 0 14 0 16: " + JSON.stringify(tc));
  ok(tc.words === "Opens when any textAlt+Space", "it reads as one sentence: " + tc.words);
  ok(tc.oneLine && tc.h === 58 && tc.w === tc.room, "short: one line in the 58 px row, as wide as the canvas: " + JSON.stringify(tc));
  // a long one (six more rules, not saved) stays one line inside the canvas: the sentence cut short with …, one key, then
  // "+1" for the gesture that didn't fit (rings.js fitWhen)
  await p.evaluate(() => { window.__rules = S.settings.rules.slice(); for (let i = 0; i < 6; i++) S.settings.rules.push(normRule({ when: "contains", ring: "text", values: ["somewhat long word " + i, "another longer word " + i] })); paintWhen(); });
  tc = await card();
  const cut = await p.$eval(".when", (e) => { const t = e.querySelector(".when-t"), m = e.querySelector(".when-more"), shown = [...e.querySelectorAll(".when-k")].filter((k) => !k.hidden).length;
    return { cut: t.scrollWidth > t.clientWidth && getComputedStyle(t).textOverflow === "ellipsis", shown, more: m && !m.hidden ? m.textContent : "" }; });
  ok(tc.oneLine && tc.h === 58 && tc.w === tc.room && cut.cut && cut.shown === 1 && cut.more === "+1", "too long for one line at 1360: still one line in the 58 px row, the words cut, a key and +1: " + JSON.stringify([tc, cut]));
  await p.setViewportSize({ width: 1920, height: 900 });
  await p.$eval(".app", (e) => { e.style.width = "1920px"; });
  await p.evaluate(() => { S.settings.rules = window.__rules; paintWhen(); });
  await p.waitForTimeout(100);
  tc = await card();
  ok(tc.oneLine && tc.h === 58, "with room, the whole sentence is one line in the 58 px row: " + JSON.stringify(tc));
  await p.$eval(".app", (e) => { e.style.width = ""; });
  await p.setViewportSize({ width: 1360, height: 881 });
  ok((await p.textContent(".tap-l")) === "Quick tap" && await p.isVisible(".ag-in[placeholder='Describe a new pill…']") && await p.isVisible(".ag-go"), "the quick tap slot and the builder bar sit under the ring");
  ok((await p.$$eval(".ring-stage .rpill", (e) => e.map((x) => x.textContent.trim()))).join() === "Improve,Fix spelling,Translate,Summarize,Ask AI,Make it shorter", "the pills are in the ring's own order (pure::ring_layout's)");
  await shot(p, "rings");
  await p.click(".pane-tabs .seg-b:has-text('Edit ring')");
  await p.waitForSelector(".rb > .insp .lk");
  await p.hover(".rpill:has-text('Translate')");
  ok((await p.$$eval(".rb > .insp .lk h4", (e) => e.map((x) => x.textContent))).join() === "Open/close animation,Pills,Spacing,Picking,Sound,Cursor", "Edit ring: groups under one heading style");
  await shot(p, "rings-edit");
  await p.close();

  // 2. The pill editor: the crumb in the top bar (the title only), Run, the start card as a sentence, the step cards, the inspector
  p = await open((s, pills) => { pills[0].hotkey = "!2"; });
  await warm(p);
  await p.click(".rpill:has-text('Improve')");
  await p.waitForSelector("#pillName");
  await p.click(".ed-steps > .steps > .step:last-child > .step-head > .st-go");
  await p.clock.runFor(1000);
  await p.waitForSelector(".ed-steps > .steps > .step:last-child[data-run='ok']");
  await p.click(".pill-panel .step-main >> nth=1");
  await p.mouse.move(5, 5);
  ok((await p.getAttribute(".ed-top .ed-back", "aria-label")) === "Back to Text selected" && (await p.textContent(".ed-top .ed-back")) === "" && (await p.textContent(".ed-top h2.ed-name")) === "Improve",
    "the top bar: Back to the ring, then the pill's name as the title");
  ok((await p.$$eval(".ed-top > *", (e) => e.map((x) => x.className))).join() === "icon-btn fill ed-back,ed-name", "the top bar is Back (a filled icon button) and the title only: no crumb, Try it or run status");
  const bk = await box(p, ".ed-top .ed-back");
  ok(bk.w === 28 && bk.h === 28 && (await p.$eval(".ed-top .ed-back", (e) => getComputedStyle(e).color)) === "rgb(237, 235, 231)", "Back is a 28 px square in t1: " + JSON.stringify(bk));
  const start = await p.$eval(".flow-start", (e) => [...e.querySelectorAll(".when-l, .when-w")].map((x) => x.textContent).join(" | ") + " :: " + e.querySelector(".fs-ring").textContent);
  ok(start === "Picked from | or with :: Text selected", "the start card is a sentence: " + start);
  ok((await p.$eval(".flow-start .when-l", (e) => e.tagName)) === "SPAN" && !(await p.$(".flow-start .fs-main")), "'Picked from' is plain text, not a button");
  ok(!(await p.$(".flow-start .fs-ico, .flow-start .step-name, .flow-start .step-set")), "no icon tile and no step-card name line in it");
  await shot(p, "editor");
  await p.close();

  // 3. Chat panel: a desktop with the panel on the canvas, the settings in the inspector, the preview following them
  p = await open((s) => { delete s.panel.mode; });   // (a file without one: the default, Where I left it)
  await warm(p);
  await sec(p, "Chat panel");
  ok((await p.textContent(".page-head h2")) === "Chat panel" && await p.isVisible(".canvas .ap-prev .qs-panel"), "the canvas shows the panel on a desktop");
  ok((await p.textContent("#nav .nav-ring.on")) === "Chat panel", "the nav names it Chat panel");
  await p.mouse.move(0, 0);
  await p.locator("#nav").screenshot({ path: path.join(out, "prompts-chat-nav.png") });
  await p.screenshot({ path: path.join(out, "prompts-chat-page.png") });
  await p.screenshot({ path: path.join(out, "pill-flow-panels-chat.png") });
  ok((await p.$$eval(".insp .gh", (e) => e.map((x) => x.textContent))).join() === "Where answers appear,Light or dark,What the panel shows", "the inspector's groups, one heading style");
  // where answers appear: Where I left it first and checked by default, no Screen row; the preview's panel off the edge
  const where = ".insp [aria-label='Where answers appear']";
  ok((await p.$$eval(`${where} .mode-card b`, (e) => e.map((x) => x.textContent))).join() === "Where I left it,Right edge,At the cursor" && await p.$eval(where, (e) => e.classList.contains("three")), "three places, Where I left it first, one row");
  ok((await p.textContent(`${where} .mode-card[aria-checked='true'] b`)) === "Where I left it" && await p.$eval(".ap-prev", (e) => e.dataset.mode === "last"), "Where I left it by default; the preview shows it");
  ok((await p.$$eval(".insp .mode-card", (e) => e.length)) === 9 && (await p.$$eval(".insp .lrow .nm", (e) => e.map((x) => x.textContent))).join() === "Text size,Font,Keep answers,Continue chats,Pinned,Intelligent UI,Source icons,Keep ready", "nine choice cards; Text size, Font, Keep answers and Pinned are rows, no Screen");
  const apBox = await box(p, ".ap-prev .qs-panel"), cvBox = await box(p, ".canvas");
  ok(cvBox.r - apBox.r > 40 && apBox.l > cvBox.l, "Where I left it: the preview's panel sits off the right edge: " + JSON.stringify([apBox, cvBox]));
  await p.click(`${where} .mode-card:has-text('Right edge')`);
  ok(await p.$eval(".ap-prev", (e) => e.dataset.mode === "right") && (await p.$$eval(".insp .lrow .nm", (e) => e.map((x) => x.textContent))).join() === "Screen,Text size,Font,Keep answers,Continue chats,Pinned,Intelligent UI,Source icons,Keep ready", "Right edge: the Screen row comes back");
  await p.click(`${where} .mode-card:has-text('Where I left it')`);
  ok(await p.$eval(".ap-prev", (e) => e.dataset.mode === "last") && !(await p.$(".insp .lrow:has-text('Screen')")), "Where I left it again: no Screen row");
  await p.click(`${where} .mode-card:has-text('Right edge')`);
  // In the pane the rows are one flat list (the pane is the box, N11) of 44 px rows at its padding, label 13.5 / 600 t1
  const grp = await p.$eval(".insp .lg", (g) => { const s = getComputedStyle(g), v = (n) => getComputedStyle(document.documentElement).getPropertyValue(n).trim().replace(/\s/g, "");
    const rows = [...g.querySelectorAll(".lrow")].map((r) => { const c = getComputedStyle(r), l = getComputedStyle(r.querySelector(".nm")); return [Math.round(r.getBoundingClientRect().height), c.paddingLeft, c.paddingRight, l.fontSize, l.fontWeight, l.color].join(); });
    return { bg: s.backgroundColor.replace(/\s/g, "") === "rgba(255,255,255,0.04)", radius: s.borderTopLeftRadius, rim: s.boxShadow.includes("inset"), rows, t1: v("--t1") }; });
  ok(!grp.bg && grp.radius === "0px" && !grp.rim, "the rows are flat in the pane: no fill, radius or rim: " + JSON.stringify(grp));
  ok(grp.rows.length === 9 && grp.rows.every((r) => r === "44,0px,0px,13.5px,600,rgb(237, 235, 231)"), "the rows are 44 px, at the pane's padding, label 13.5 / 600 t1: " + grp.rows.join(" | "));
  ok(!(await p.$(".insp .grp .grp, .insp .lg .lg, .insp .lg .mode-card")), "no box in a box: the choice cards stay outside the group");
  // the cards' art draws in the card's ink (currentColor) and .a-ink, never a literal colour
  const arts = await p.$$eval(".insp .mode-card svg.art", (e) => e.map((x) => x.outerHTML));
  ok(arts.length === 9 && arts.every((a) => !/#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(/i.test(a)), "the choice cards' art holds no colour literal");
  ok(await p.$eval(".insp .mode-card:has-text('Light') svg.art", (s) => getComputedStyle(s.querySelector(".a-ink")).fill === "rgb(15, 15, 14)" && getComputedStyle(s).color === "rgb(237, 235, 231)"), "art ink: t1, dark ink on the light mock");
  // the Preview chip is the neutral badge (20 px pill, 12 / 600 t2)
  const chip = await p.$eval(".canvas .pv-chip", (e) => { const s = getComputedStyle(e); return [e.classList.contains("badge"), Math.round(e.getBoundingClientRect().height), s.borderTopLeftRadius, s.fontSize, s.fontWeight, s.color].join(); });
  ok(chip === "true,20,999px,12px,600,rgb(170, 168, 164)", "the Preview chip is the neutral badge: " + chip);
  ok((await p.$$eval(".insp [aria-label='What the panel shows'] .mode-card", (e) => e.map((x) => x.textContent.trim()))).join() === "Just the answer,With the model,Full details", "what the panel shows: Just the answer, With the model, Full details");
  ok(!(await p.textContent(".insp")).includes("Sources and cost"), "no 'Sources and cost' card");
  ok(!(await p.$(".ap-prev .ap-task")), "no taskbar and its coloured boxes on the desktop");
  // which of the preview's parts show: every match of sel, visible or not
  const shown = (sel) => p.$$eval(".ap-prev " + sel, (l) => l.map((e) => e.getClientRects().length > 0));
  const allShown = async (sel) => { const l = await shown(sel); return l.length > 0 && l.every(Boolean); };
  const noneShown = async (sel) => { const l = await shown(sel); return l.length > 0 && !l.some(Boolean); };
  await p.click(".insp .mode-card:has-text('Light')");
  await p.click(".insp .mode-card:has-text('At the cursor')");
  await p.click(".insp .mode-card:has-text('Just the answer')");
  ok(await p.$eval(".ap-prev", (e) => e.dataset.theme === "light" && e.dataset.mode === "cursor" && e.dataset.view === "minimal"), "the preview follows the choices");
  const qs = await p.$eval(".ap-prev .qs-panel", (e) => { const c = (s, k) => getComputedStyle(e.querySelector(s))[k]; return [c(".qs-hd b", "fontWeight"), c(".qs-body", "fontWeight"), c(".qs-q", "fontFamily").replace(/"/g, "").startsWith("Geist"), c(".qs-comp", "color"), c(".qs-a", "fontFamily").replace(/"/g, "").startsWith("Geist"), c(".qs-a", "fontWeight"), c(".qs-a b", "fontWeight")].join(); });
  ok(qs === "600,500,true,rgb(138, 137, 133),true,400,600", "the light preview mirrors the answer page (B8): 600 header, 500 around the answer, Geist 400 answer with 600 bold, Geist chrome, its placeholder ink: " + qs);
  ok(await noneShown(".qs-model") && await noneShown(".qs-meta"), "Just the answer: no model, no sources");
  ok(!(await p.$(".insp .lrow:has-text('Screen')")), "Screen is for the right edge only");
  ok(await p.$eval(".insp .lg > .lrow", (r) => getComputedStyle(r).backgroundImage === "none"), "without Screen, Text size is first: no hairline above it");
  await p.click(".insp .mode-card:has-text('Right edge')");
  ok(await p.$eval(".insp .lrow:has-text('Text size')", (r) => getComputedStyle(r).backgroundImage !== "none"), "with Screen back, Text size has its hairline again");
  await p.setViewportSize({ width: 1100, height: 520 });
  ok(await p.$eval(".insp .lg", (g) => g.clientHeight === g.scrollHeight && g.closest(".insp").scrollHeight > g.closest(".insp").clientHeight), "a short window scrolls the pane; the rows group never squeezes shut");
  await p.setViewportSize({ width: 1360, height: 881 });
  await p.click(".insp .mode-card:has-text('System')");
  await p.click(".insp .mode-card:has-text('Full details')");
  ok(await allShown(".qs-model") && await allShown(".qs-meta") && await allShown(".qs-st"), "Full details: the model, the sources and the stats");
  await p.click(".insp .mode-card:has-text('With the model')");
  ok(await allShown(".qs-model") && await allShown(".qs-meta") && (await p.textContent(".ap-prev .qs-meta")).includes("sources"), "With the model: the model and the sources");
  ok(await noneShown(".qs-st"), "With the model: no stats");
  await p.mouse.move(5, 5);
  await shot(p, "panel");
  // Font (panel.font): the shared dropdown with a search box; the answer page's two faces first, then the installed
  // families (op fonts); each row drawn in its own face; a pick restyles the preview's answer and is saved
  const fontDd = "button.dd[aria-labelledby=fontLbl]";
  ok((await p.textContent(fontDd)).trim() === "Geist" && /typeface/.test(await p.getAttribute("#fontLbl + .help.at-label", "title")), "Font: Geist by default, its label's ? says what it sets");
  await p.click(fontDd);
  const optNames = () => p.$$eval(".popup .opt .grow", (o) => o.map((x) => x.textContent));
  await until(p, () => document.querySelectorAll(".popup .opt").length === 8, null, { what: "the fonts list" });
  ok((await optNames()).join() === "Geist,Source Serif 4,Arial,Cascadia Code,Georgia,Segoe UI,Times New Roman,Verdana", "bundled first, then the installed ones: " + (await optNames()).join());
  ok(await p.isVisible(".popup .search input"), "the list has a search box");
  const faces = await p.$$eval(".popup .opt .grow", (o) => o.map((x) => [x.textContent, getComputedStyle(x).fontFamily]));
  ok(faces.every(([nm, f]) => f.startsWith(`"${nm}"`) || f.startsWith(nm + ",")), "each row in its own face: " + JSON.stringify(faces));
  await until(p, () => document.fonts.check('16px "Source Serif 4"'), null, { what: "Source Serif 4 to load in Settings" });
  await p.fill(".popup .search input", "ge");
  await p.mouse.move(5, 5);
  await p.screenshot({ path: path.join(out, "answer-font-picker-open.png") });
  await p.fill(".popup .search input", "geo");
  ok((await optNames()).join() === "Georgia", "typing geo leaves Georgia: " + (await optNames()).join());
  await p.click(".popup .opt:has-text('Georgia')");
  ok((await p.textContent(fontDd)).trim() === "Georgia" && /^"?Georgia/.test(await p.$eval(".ap-prev .qs-a", (e) => getComputedStyle(e).fontFamily)), "Georgia: the preview's answer is in Georgia");
  ok(/^"?Geist/.test(await p.$eval(".ap-prev .qs-q", (e) => getComputedStyle(e).fontFamily)), "the preview's question (chrome) stays Geist");
  await flushSave(p);
  await until(p, () => mock.settings && mock.settings.panel.font === "Georgia", null, { what: "panel.font Georgia saved" });
  await p.mouse.move(5, 5);
  await p.screenshot({ path: path.join(out, "answer-font-preview-georgia.png") });
  await p.click(fontDd);
  await p.click(".popup .opt:has-text('Geist')");
  ok(await p.$eval(".ap-prev", (e) => e.style.getPropertyValue("--answer-font") === "") && /^"?Geist/.test(await p.$eval(".ap-prev .qs-a", (e) => getComputedStyle(e).fontFamily)), "Geist again: the preview's own font");
  // a bad panel.font normalizes to Geist (store.rs, T6)
  const norm = await p.evaluate(() => [123, "", "  ", "__QS_FONT__", "a\nb", "x".repeat(101), null, " Georgia "].map((v) => normalize({ ...clone(FALLBACK_DEFAULTS), panel: { ...FALLBACK_DEFAULTS.panel, font: v } }).panel.font).join("|"));
  ok(norm === "Geist|Geist|Geist|Geist|Geist|Geist|Geist|Georgia", "normalize: a bad font is Geist, a name is trimmed: " + norm);
  await p.close();

  // A saved font that isn't installed shows until the list comes, then Geist (the setting stays until a pick)
  p = await open((s) => { s.panel.font = "Gone Font"; });
  await sec(p, "Chat panel");
  ok((await p.textContent(fontDd)).trim() === "Gone Font" && /^"?Gone Font/.test(await p.$eval(".ap-prev", (e) => e.style.getPropertyValue("--answer-font"))), "before the list: the saved name");
  await p.click(fontDd);
  await until(p, () => document.querySelectorAll(".popup .opt").length === 8, null, { what: "the fonts list" });
  ok((await p.textContent(fontDd)).trim() === "Geist" && await p.$eval(".ap-prev", (e) => e.style.getPropertyValue("--answer-font") === "") && !(await optNames()).includes("Gone Font"),
    "once the list came: Geist, and the missing one isn't listed");
  await p.keyboard.press("Escape");
  ok(await p.evaluate(() => S.settings.panel.font) === "Gone Font", "the setting is kept until a pick");
  await p.close();

  // Notes: right after Chat panel in the nav; where the notes panel appears (Where I left it by default) and Pinned
  p = await open((s) => { delete s.notes.place; });   // (a file without one: Where I left it)
  await sec(p, "Notes");
  ok((await p.$$eval("#nav .nav-secs .nav-ring", (e) => e.map((x) => x.textContent.trim()))).slice(0, 2).join() === "Chat panel,Notes", "Notes is the section right after Chat panel");
  ok((await p.textContent(".page-head h2")) === "Notes" && await p.isVisible(".canvas .np-prev .np-panel.gl"), "the canvas shows the notes panel's glass on a desktop");
  // the panel is the note window's own component (notes.html's classes, settings.css .note-app), the same one the Theme
  // preview shows: its 184 px list (New note, the open note current), a hairline, the note's lines (the first the title),
  // the pin and the ×; inert, so nothing in it takes focus
  const npc = await p.$eval(".np-prev .np-panel", (e) => { const a = e.querySelector(":scope > .note-app"), cs = (s) => getComputedStyle(e.querySelector(s));
    return [e.inert, e.classList.contains("mode-panel"), getComputedStyle(a).gridTemplateColumns.split(" ")[0], [...a.querySelectorAll(".list .nrow")].map((r) => r.textContent).slice(0, 2).join("+"),
      a.querySelector(".nrow[aria-current='true']").textContent, a.querySelectorAll(".ed > div").length, cs(".ed > div").fontSize + "/" + cs(".ed > div").fontWeight,
      !!a.querySelector(".pane > .pin[aria-pressed='false']") && !!a.querySelector(".pane > .x"), !e.querySelector(".tp-lines")].join("|"); });
  ok(npc === "true|true|184px|New note+Ideen fürs Wochenende|Ideen fürs Wochenende|4|16px/600|true|true", "the notes panel is the note window's component, a short note open: " + npc);
  // a narrow canvas shrinks the list before the open note: the note stays wider than the list
  const vp = p.viewportSize();
  await p.setViewportSize({ width: 900, height: vp.height });
  const npw = await p.$eval(".np-prev .note-app", (a) => [a.querySelector(".list").offsetWidth, a.querySelector(".ed").offsetWidth]);
  ok(npw[1] > npw[0], "on a narrow canvas the open note stays wider than the list: " + npw);
  await p.setViewportSize(vp);
  await sec(p, "Theme");
  ok(await p.$eval(".th-prev .np-panel.gl.mode-panel > .note-app .ed", (e) => e.textContent) === await p.evaluate(() => notesPanel().querySelector(".ed").textContent) && !(await p.$(".th-prev .tp-doc")),
    "the Theme preview shows the same notes panel, not a faked document");
  await sec(p, "Notes");
  const nWhere = ".insp [aria-label='Where the notes panel appears']";
  ok((await p.$$eval(".insp .gh", (e) => e.map((x) => x.textContent))).join() === "Where the notes panel appears", "one group heading");
  ok((await p.$$eval(`${nWhere} .mode-card b`, (e) => e.map((x) => x.textContent))).join() === "Where I left it,By the cursor", "two places: Where I left it, By the cursor");
  ok((await p.textContent(`${nWhere} .mode-card[aria-checked='true'] b`)) === "Where I left it" && await p.$eval(".np-prev", (e) => e.dataset.place === "last"), "Where I left it by default; the preview shows it");
  ok(await p.$eval(`${nWhere} .mode-card:first-child svg.art`, (s) => s.outerHTML) === await p.evaluate(() => { const d = document.createElement("div"); d.innerHTML = LAST_ART; return d.innerHTML; }), "Where I left it wears the Chat panel's own art (LAST_ART)");
  ok(!/#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(/i.test(await p.$eval(nWhere, (e) => e.innerHTML)), "the cards' art holds no colour literal");
  ok((await p.$$eval(".insp .lrow .nm", (e) => e.map((x) => x.textContent))).join() === "Pinned" && (await p.getAttribute(".insp .lrow button.switch", "aria-checked")) === "false", "a Pinned row, off by default");
  ok(!(await p.$(".insp .lg .mode-card")) && !(await p.isVisible(".np-prev .ap-cur")), "no box in a box; no cursor on the desktop for Where I left it");
  await p.mouse.move(0, 0);
  await p.screenshot({ path: path.join(out, "pill-flow-panels-notes.png") });
  const cursorSave = p.waitForEvent("console", { predicate: (m) => m.text().startsWith("[mock host] save") });
  await p.click(`${nWhere} .mode-card:has-text('By the cursor')`);
  ok((await (await cursorSave).args()[1].jsonValue()).notes.place === "cursor" && await p.$eval(".np-prev", (e) => e.dataset.place === "cursor"), "By the cursor is saved as notes.place and moves the preview");
  const cur = await box(p, ".np-prev .ap-cur"), np = await box(p, ".np-prev .np-panel");
  ok(np.l > cur.l && np.t > cur.t && np.l - cur.l < 40 && np.t - cur.t < 40, "By the cursor: the panel just right-below the cursor: " + JSON.stringify([cur, np]));
  await p.mouse.move(0, 0);
  await p.screenshot({ path: path.join(out, "pill-flow-panels-notes-cursor.png") });
  const pinSave = p.waitForEvent("console", { predicate: (m) => m.text().startsWith("[mock host] save") });
  await p.click(".insp .lrow button.switch");
  ok((await (await pinSave).args()[1].jsonValue()).notes.pinned === true, "the Pinned switch saves notes.pinned");
  await p.close();
  p = await open((s) => { s.notes.pinned = true; s.notes.place = "elsewhere"; });
  await sec(p, "Notes");
  ok((await p.getAttribute(".insp .lrow button.switch", "aria-checked")) === "true" && (await p.textContent(`${nWhere} .mode-card[aria-checked='true'] b`)) === "Where I left it", "Pinned follows notes.pinned; an unknown place loads as Where I left it");
  await p.close();

  // The preview's panel wears the theme's glass, light or dark like the panel (the sample's theme is Liquid glass)
  const panelBg = (p) => p.$eval(".ap-prev .qs-panel", (e) => { const [r, g, b, a = 1] = getComputedStyle(e).backgroundColor.match(/[\d.]+/g).map(Number); return { r, g, b, a }; });
  for (const [theme, dark, light] of [
    ["clear", (c) => c.r === 0 && c.g === 0 && c.b === 0 && Math.abs(c.a - 0.2) < 0.01, (c) => c.r > 200 && c.g > 200 && c.b > 200 && Math.abs(c.a - 0.8) < 0.01],
    ["acrylic", (c) => c.r === 30 && c.g === 29 && c.b === 28 && Math.abs(c.a - 0.7) < 0.01, (c) => c.r > 200 && c.g > 200 && c.b > 200 && Math.abs(c.a - 0.7) < 0.01],
    ["liquid", (c) => c.r === 30 && Math.abs(c.a - 0.35) < 0.01, (c) => c.r > 200 && Math.abs(c.a - 0.35) < 0.01],
    ["flat", (c) => c.r < 40 && c.a === 1, (c) => c.r > 200 && c.a === 1]]) {
    p = await open((s) => { s.theme.name = theme; });
    await sec(p, "Chat panel");
    await p.click(".insp .mode-card:has-text('Dark')");
    const d = await panelBg(p);
    ok(dark(d), `${theme}, dark: the panel's glass is the dark tint: ${JSON.stringify(d)}`);
    await p.click(".insp .mode-card:has-text('Light')");
    const l = await panelBg(p);
    ok(light(l), `${theme}, light: the panel's glass is the light tint: ${JSON.stringify(l)}`);
    await p.close();
  }

  // 4. Models: the lists on the canvas (no Models list: a provider's models are in its pane, Add model under them), the
  // picked provider's key in the inspector
  p = await open();
  await warm(p);
  await nav(p, "Models");
  ok(!(await p.$(".canvas .models-sec, .canvas .mrow")) && await p.isVisible("#modInsp .models-sec > .prov-models + .btn:has-text('Add model')") && await p.isVisible(".canvas .keys-sec > .keys-list + .btn:has-text('Add key')")
    && (await p.$$eval(".canvas .gh", (e) => e.map((x) => x.textContent))).join() === "Providers,API keys,Built-in models", "Add model under the pane's models, Add key under its list; Providers, API keys, Built-in models");
  ok(await p.$eval("#modInsp .models-sec", (s) => s.querySelector(".btn").getBoundingClientRect().left === s.querySelector(".prov-models").getBoundingClientRect().left), "Add model sits at the left, under the models");
  ok(await p.$eval(".canvas section:has(.prov-row) > .gh", (e) => e.textContent === "Providers") && (await p.getAttribute("#modInsp", "aria-label")) === "Selected provider", "the heading and the pane say Providers");
  const provs = () => p.$$eval(".canvas section:has(.prov-row) > .lg > .prov-row .nm", (e) => e.map((x) => x.textContent).join());
  ok((await provs()) === "Anthropic,Google Gemini,Built-in,Local,TypeSafe (Jev),OpenAI", "in use first (Anthropic, Google: their variables set; Built-in: a model), then the rest, then those switched off (OpenAI): " + (await provs()));
  // a key saved for OpenAI, Google off: OpenAI moves up, the rest keep their order
  await p.evaluate(() => {
    S.settings.providers.google.keySource = "none";
    Object.assign(S.settings.providers.openai, { keySource: "paste", key: "AQAAblob" });
    renderPage();
  });
  ok((await provs()) === "Anthropic,OpenAI,Built-in,Local,TypeSafe (Jev),Google Gemini", "in use, the rest, switched off (Google), each part in its usual order: " + (await provs()));
  await p.click(".prow[data-prov='builtin']");
  ok((await p.textContent("#modInsp .ins-head b")) === "Built-in" && !(await p.$("#modInsp .grp-rows")) && (await p.$$eval("#modInsp .prov-models .lrow", (e) => e.map((r) => r.dataset.id).join())) === "qwen",
    "Built-in's pane: no key, its models");
  await p.click("#modInsp .models-sec > .btn:has-text('Add model')");
  await p.waitForSelector(".modal .pick-list .opt");
  ok(!(await p.$(".modal .mode-card")) && (await p.locator(".modal .pick-list .opt").count()) === 3 &&(await p.getAttribute(".modal .seg [role=radio]:has-text('Low')", "aria-checked")) === "true",
    "its Add model opens the dialog for Built-in's models only, at Low");
  await p.keyboard.press("Escape");
  await p.waitForSelector(".modal", { state: "detached" });
  // a model on a provider that is switched off: under More providers, in its pane
  await p.evaluate(() => { S.settings.models.push({ id: "mis", name: "Mis", provider: "mistral", model: "mistral-small", effort: "medium", fallback: false }); renderPage(); });
  await p.click(".more-b");
  await p.click(".more-provs .prow[data-prov='mistral']");
  ok(await p.isVisible("#modInsp .prov-models .lrow[data-id='mis']"), "a model on a switched-off provider is in its pane, under More providers");
  // a delete from the pane gives focus to Add model
  await p.click("#modInsp .prov-models .lrow[data-id='mis']");
  await p.click(".modal .btn.danger:has-text('Delete')");
  await p.click(".modal .btn.danger:has-text('Delete')");
  ok(await p.waitForFunction(() => document.activeElement && document.activeElement.matches("#modInsp .models-sec > .btn"), null, { timeout: 3000 }).then(() => true, () => false)
    && !(await p.$("#modInsp .prov-models")), "deleted: gone from the pane, focus on Add model");
  await p.close();
  p = await open();
  await warm(p);
  await nav(p, "Models");
  ok((await p.getAttribute(".prow[data-prov='anthropic']", "class")).includes("sel") && (await p.textContent("#modInsp .ins-head b")) === "Anthropic", "the first provider is picked, its key in the inspector");
  await p.click(".prow:has-text('Google')");
  ok((await p.textContent("#modInsp .ins-head b")) === "Google Gemini" && (await p.$$eval(".prow.sel", (e) => e.length)) === 1, "another row picks it");
  await p.click(".prow:has-text('Anthropic')");
  // Models: logo tiles, the pane title, the inspector's group and its models as list rows
  const tile = await p.$eval(".prow[data-prov='anthropic'] .ico-c", (e) => { const s = getComputedStyle(e), r = e.getBoundingClientRect(), g = e.querySelector("svg").getBoundingClientRect(); return [r.width, r.height, s.borderRadius, s.backgroundColor, g.width].join(); });
  ok(tile === "30,30,8px,rgba(255, 255, 255, 0.08),16", "a provider row's logo sits in a 30 px --s3 tile, radius 8, at 16: " + tile);
  ok(await p.$$eval(".canvas .lrow > .ico-c", (e) => e.length >= 8 && e.every((c) => c.getBoundingClientRect().width === 30)), "every row on the page has the tile, so the names line up");
  const title = await p.$eval("#modInsp .ins-head b", (e) => { const s = getComputedStyle(e); return [s.fontSize, s.fontWeight, s.color, /Geist/.test(s.fontFamily)].join(); });
  ok(title === "18px,600,rgb(237, 235, 231),true" && !(await p.$("#modInsp .gh .logo, #modInsp .ins-head svg")), "the pane title is the provider in Geist 18/600 t1, no header icon: " + title);
  const kgrp = await p.$eval("#modInsp .grp-rows", (e) => { const s = getComputedStyle(e), r = e.firstElementChild.getBoundingClientRect(); return [s.backgroundColor, s.borderRadius, Math.round(r.height), s.boxShadow.includes("0.5px")].join(); });
  ok(kgrp === "rgba(0, 0, 0, 0),0px,44,false", "the key settings are one flat list in the pane: no fill, radius or rim, rows 44: " + kgrp);
  ok(await p.$$eval("#modInsp .prov-models > *", (e) => e.length === 2 && e.every((r) => r.matches("button.lrow") && Math.round(r.getBoundingClientRect().height) === 44)) && !(await p.$(".row.modl")), "the service's models are list rows");
  await p.mouse.move(5, 5);
  await shot(p, "models");
  // a long model id saved from the inspector's row: it ends in "…", the chevron stays in the row, focus comes back to the row
  await p.click("#modInsp .prov-models .lrow:has-text('Haiku')");
  await p.fill(".modal input[placeholder^='Pick one below']", "claude-some-extremely-long-model-identifier-20251231-preview-experimental");
  await p.click(".modal .modal-foot .btn.primary");
  await p.waitForSelector(".modal", { state: "detached" });
  await p.waitForFunction(() => document.activeElement && document.activeElement.matches("#modInsp .prov-models .lrow"));
  const long = await p.$eval("#modInsp .prov-models .lrow[data-id='fast']", (r) => {
    const id = r.querySelector(".m-id"), ch = r.querySelector(".i").getBoundingClientRect(), rr = r.getBoundingClientRect();
    return [id.scrollWidth > id.clientWidth, getComputedStyle(id).textOverflow, ch.right <= rr.right - 8, document.activeElement === r].join();
  });
  ok(long === "true,ellipsis,true,true", "a long model id ends in an ellipsis, the chevron stays inside the row, focus is back on the row: " + long);
  // a model moved to another provider: the pane follows it there, focus on its row
  await p.click("#modInsp .prov-models .lrow[data-id='strong']");
  await p.click(".modal .mode-card:has-text('Google Gemini')");
  await p.fill(".modal input[placeholder^='Pick one below']", "gemini-3.5-flash");
  await p.click(".modal .modal-foot .btn.primary");
  await p.waitForSelector(".modal", { state: "detached" });
  ok(await p.waitForFunction(() => document.activeElement && document.activeElement.matches("#modInsp .prov-models .lrow[data-id='strong']"), null, { timeout: 3000 }).then(() => true, () => false)
    && (await p.textContent("#modInsp .ins-head b")) === "Google Gemini" && (await p.getAttribute(".prow[data-prov='google']", "class")).includes("sel"),
    "a model moved to Google: Google's pane, focus back on the model's row");
  await p.close();

  // 5. Shortcuts: Global, Rings and Pills as lists, nothing to inspect (the player and volume are Settings → Media's)
  p = await open((s, pills) => {
    s.gesture = G("n");
    const text = s.rings.find((r) => r.id === "text");
    text.hotkeys = ["!1"]; text.gesture = G("circle");
    pills[0].hotkey = "!2"; pills[2].gesture = G("tick");
  });
  await warm(p);
  await nav(p, "Shortcuts");
  await p.click(".sc-card:has(h3:text-is('Pills')) .sc-add").catch(() => {});
  ok((await p.$$eval(".canvas .sc-card .gh", (e) => e.map((x) => x.textContent))).join() === "Global,Rings,Pills" && !(await p.$(".insp")) && await p.$("#view .wb.solo, #view > .page.solo"), "three lists on the canvas, no inspector");
  await p.keyboard.press("Escape");
  await p.mouse.move(5, 5);
  await shot(p, "shortcuts");
  // Settings → Media: the list on the canvas, the volume sound in the inspector
  await sec(p, "Media");
  ok((await p.$$eval(".canvas .md-card .lrow .nm", (e) => e.map((x) => x.textContent))).join() === "Default player,Volume,Volume step,Volume look,Overlay time,Show song,Brightness,Brightness step" && (await p.textContent(".insp .gh")) === "Volume sound",
    "Media: the player, the volume, the song and the brightness on the canvas, the volume sound in the inspector");
  await p.mouse.move(5, 5);
  await shot(p, "media");
  await p.close();

  // 6. Theme: the ring's pills, the prompt bar and the chat panel in the chosen glass, its values in the inspector. Only
  // that preview wears the theme: the Settings window is always the sky
  p = await open();
  await warm(p);
  const look = (sel) => p.$eval(sel, (e) => { const s = getComputedStyle(e); return [s.backgroundColor, s.backgroundImage, s.backdropFilter, s.borderTopColor, s.boxShadow].join(" | "); });
  const ringPill = await look(".ring-stage .rpill");
  await sec(p, "Theme");
  ok(await p.isVisible(".th-prev .rpill") && await p.isVisible(".th-prev .tp-bar.gl") && await p.isVisible(".th-prev .tp-ans.gl"), "the canvas: pills, the prompt bar, the chat panel");
  ok((await p.textContent(".insp .gh")) === "Liquid glass" && (await p.$$eval(".insp .rl-field label", (e) => e.length)) === 10, "the inspector: the chosen theme's ten values");
  // The bar's hint is t1 at 75 % (--gl-hint: t2's grey is lost on a light glass), the glass ink t1, the send button the accent; the cards' art
  // keeps literal colours only in its faked wallpaper; the sliders are one inspector group whose rows fit it
  const ink = await p.$eval(".th-prev .tp-bar", (b) => { const s = getComputedStyle(b), t = getComputedStyle(b.querySelector(".tp-send")); return [s.color, s.fontSize, t.backgroundColor, t.color].join(); });
  ok(ink === "color(srgb 0.929412 0.921569 0.905882 / 0.75),14px,rgb(238, 234, 227),rgb(20, 19, 17)" && await p.$eval(".th-prev .tp-ans.gl", (e) => getComputedStyle(e).color) === "rgb(237, 235, 231)",
    "the bar's hint t1 at 75 %, 14 px, the send button accent with on-accent ink, the glass ink t1: " + ink);
  const art = await p.$$eval(".th-card .mode-card svg.art", (svgs) => svgs.flatMap((s) => [...s.querySelectorAll("[fill], [stroke], [stop-color]")]
    .filter((e) => !/^th[ALF]$/.test(e.parentElement.id) && !(e.tagName === "rect" && /^url\(#th[ALF]\)$/.test(e.getAttribute("fill"))))
    .flatMap((e) => ["fill", "stroke", "stop-color"].map((a) => e.getAttribute(a)).filter((v) => v && !/^(url\(#th\w+\)|currentColor|none)$/.test(v)))));
  ok(!art.length, "the cards' art: no literal colour outside the wallpaper (glass on .a-* tokens, rims currentColor): " + art.join(", "));
  const flatArt = await p.$eval(".th-card .mode-card:has-text('Flat') svg.art", (s) => ["a-chip", "a-pop"].map((c) => [...s.querySelectorAll("." + c)].map((e) => getComputedStyle(e).fill).join("/")).join(" | "));
  ok(flatArt === "rgb(30, 30, 30) | rgb(35, 35, 35)/rgb(35, 35, 35)", "Flat's art draws its bar in --chip and its pills in --pop: " + flatArt);
  ok(await p.$eval(".th-card .th-fields", (g) => g.matches(".grp-rows") && [...g.children].every((r) => r.getBoundingClientRect().right <= g.getBoundingClientRect().right + .5 && Math.round(r.getBoundingClientRect().height) === 44)),
    "the glass sliders: one inspector group, 44 px rows inside it");
  const chrome = async () => [await p.evaluate(() => ["--pill-tint", "--pill-filter", "--gl-bg", "--gl-filter", "--gl-border", "--gl-shadow", "--gl-sheen"].map((v) => getComputedStyle(document.documentElement).getPropertyValue(v).trim()).join(" | ")),
    ...await Promise.all(["body", ".app", ".side", ".page-head", ".canvas", ".insp"].map(look))].join("\n");
  const bar = () => look(".th-prev .tp-bar.gl"), pill = () => look(".th-prev .rpill");
  const slide = (x) => p.$eval(".insp .rl-field input[type=range]", (e, x) => { e.value = x; e.dispatchEvent(new Event("input", { bubbles: true })); }, x);
  const base = await chrome(), liquidBar = await bar(), liquid = [liquidBar, await pill()].join();
  await p.click(".insp .mode-card:has-text('Flat')");
  ok((await chrome()) === base, "picking Flat leaves the Settings chrome as it was");
  ok([await bar(), await pill()].join() !== liquid && (await bar()).startsWith("rgb(26, 26, 25)"), "picking Flat changes the glass the preview wears: " + (await bar()));
  await p.click(".insp .mode-card:has-text('Liquid glass')");
  ok((await chrome()) === base && [await bar(), await pill()].join() === liquid, "back to Liquid glass: the preview's glass as it was, the chrome unchanged");
  await slide(80);
  ok((await chrome()) === base && (await bar()) !== liquidBar && (await bar()).startsWith("rgba(30, 29, 28, 0.8)"), "a slider (Panel tint) moves the preview's glass only: " + (await bar()));
  await slide(35);
  await p.mouse.move(5, 5);
  await shot(p, "theme");
  await p.click(".insp .mode-card:has-text('Flat')");
  await p.mouse.move(5, 5);
  await shot(p, "theme-flat");
  await nav(p, "Rings");
  await p.waitForSelector(".ring-stage .rpill");
  ok((await look(".ring-stage .rpill")) !== ringPill && (await look(".ring-stage .rpill")).startsWith("rgb(39, 38, 37)"), "the Rings page's pills wear the ring's look: Global, now Flat");
  await p.close();

  // 7. File search: the switch as the list's first row, the controls as one list in the middle (no preview, no inspector)
  p = await open();
  await warm(p);
  await sec(p, "File search");
  await p.waitForSelector(".fs-status .fs-line");
  ok(await p.isVisible(".fs-list > .switch-row:first-child button.switch[aria-checked='true']") && await p.isVisible(".canvas > .col.center > .lg.fs-list .fs-status"), "the switch (On) is the list's first row; the controls in one list on the canvas");
  ok(!(await p.$(".fs-card .insp, .fs-card .pv-chip, .fs-card .gl, .fs-card .tp-doc, .fs-card .fp-doc2")), "no preview mock and no inspector");
  ok((await p.textContent(".fs-line")) === "31,000 of 50,000 files" && (await p.$$eval(".fs-list .io-row .sw-text", (e) => e.map((x) => x.textContent))).join() === "Search by meaning,Index,On battery" && (await p.$$eval(".fs-sec > .gh", (e) => e.map((x) => x.textContent))).join() === "Folders,Skip", "the status line, then the rows (no Find files action row: the stock ring has one); Folders and Skip under the list");
  await p.mouse.move(5, 5);
  await shot(p, "files");
  await p.close();

  // 8. System and Backup
  p = await open();
  await warm(p);
  await sec(p, "System");
  ok((await p.$$eval(".canvas .sys-card:not(.sys-models) .lrow .nm", (e) => e.map((x) => x.textContent))).join() === "Start with Windows,Your languages,Excluded apps,Step aside in full screen,Keep result on clipboard,Appearance,Messages stay,Reduce motion,Done sound,Error sound,Welcome" && (await p.textContent(".insp .gh")) === "Your languages", "System: eleven rows (the last opens the welcome window), the languages in the inspector");
  await p.mouse.move(5, 5);
  await shot(p, "system");
  await sec(p, "Backup");
  ok(!(await p.$(".page > .insp")) && (await p.$$eval(".canvas .lrow .nm", (e) => e.map((x) => x.textContent))).join() === "Settings file,Chats,Reset", "Backup: no inspector, the settings file, chats and Reset in one list");
  await p.mouse.move(5, 5);
  await shot(p, "backup");
  await p.close();

  // 9. A page's header holds only its title: in the top band right of the nav, the window's × is the only control
  const CTRL = "button, input, select, textarea, [role=switch], [role=button], [contenteditable=true], a[href]";
  const topBand = (p) => p.evaluate((ctrl) => {
    const head = document.querySelector(".page-head, .page-top, .rb-top"), hb = head.getBoundingClientRect();
    const inBand = [...document.querySelectorAll(ctrl)].filter((e) => { const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && r.left >= hb.left - 1 && r.top < hb.bottom - 1 && r.bottom > hb.top; });
    return { inHead: head.querySelectorAll(ctrl).length, band: inBand.map((e) => e.id || e.getAttribute("aria-label") || e.textContent.trim()) };
  }, CTRL);
  const bare = async (p, name) => {
    const t = await topBand(p);
    ok(t.inHead === 0 && t.band.join() === "closeBtn", `${name}: the header has no control, the top band only the window's ×: ${JSON.stringify(t)}`);
  };
  p = await open();
  await p.click("#nav .nav-ring:has-text('Text')");
  await p.waitForSelector(".ring-stage .rpill");
  await bare(p, "Rings");
  await nav(p, "Models"); await p.waitForSelector(".models-sec");
  await bare(p, "Models");
  await nav(p, "Shortcuts"); await p.waitForSelector(".page-head h2:has-text('Shortcuts')");
  await bare(p, "Shortcuts");
  for (const s of ["Chat panel", "Notes", "Theme", "File search", "Media", "System", "Backup"]) {
    await sec(p, s); await p.waitForSelector(`.page-head h2:has-text('${s}')`);
    await bare(p, s);
  }
  // where the controls are. File search: its switch is the list's first row and turns file search off
  await sec(p, "File search");
  ok(await p.$eval(".fs-card .fs-list", (l) => l.firstElementChild.matches(".switch-row") && l.firstElementChild.querySelector(".sw-text").textContent === "File search" && !!l.firstElementChild.querySelector("button.switch[aria-checked='true']")), "File search: the On switch is the list's first row");
  const offSave = p.waitForEvent("console", { predicate: (m) => m.text().startsWith("[mock host] save") });
  await p.click(".fs-list > .switch-row button.switch");
  const savedFiles = await (await offSave).args()[1].jsonValue();
  ok(savedFiles.files.on === false && (await p.getAttribute(".fs-list > .switch-row button.switch", "aria-checked")) === "false", "and turns file search off, saved");
  // Models: Add model under the picked provider's models opens the model dialog, set to that provider
  await nav(p, "Models");
  await p.click(".models-sec > .btn:has-text('Add model')");
  ok((await p.getAttribute(".modal .mode-card:has-text('Anthropic')", "aria-checked")) === "true", "Add model in the provider's pane opens the add-model dialog, set to it");
  await p.keyboard.press("Escape");
  // Rings: Edit ring starts with the ring's own controls (Name, Add, Ring); the foot holds only Reset. Order is in the trigger's pane
  await p.click("#nav .nav-b:has-text('Rings')");
  await p.click("#nav .nav-ring:has-text('File selected')");
  await p.click(".pane-tabs .seg-b:has-text('Edit ring')");
  const lk = await p.$eval(".rb > .insp", (pane) => { const tabs = pane.querySelector(".pane-tabs"), first = tabs.nextElementSibling.firstElementChild;
    return { first: first.className, rows: [...first.children].map((r) => r.firstElementChild.textContent), foot: [...pane.querySelectorAll(".lk-foot > button")].map((b) => b.textContent) }; });
  ok(lk.first === "lk-ring" && lk.rows.join() === "Name,Add,Ring,Library,Look" && lk.foot.join() === "Reset", "Edit ring opens with the ring's rows Name, Add, Ring, Library, Look; the foot only Reset: " + JSON.stringify(lk));
  const order = ".when-pane .row:has(> .lab:text-is('Order'))";
  await p.click(".when-edit");
  ok(await p.isDisabled(`${order} button:has-text('Earlier')`) && !(await p.isDisabled(`${order} button:has-text('Later')`)), "the first ring with rules can't be checked earlier, only later");
  await p.click("#nav .nav-ring:has-text('Text')");
  ok(!(await p.$(".when-pane")), "the pane belongs to the ring shown: another ring closes it");
  await p.click(".when-edit");
  ok(!(await p.isDisabled(`${order} button:has-text('Earlier')`)), "the next one can be checked earlier");
  await p.keyboard.press("Escape");
  await p.fill(".lk-ring input.input", "Words");
  await p.press(".lk-ring input.input", "Enter");
  ok((await p.textContent(".rb-top .rb-title")) === "Words" && await p.isVisible("#nav .nav-ring.on:has-text('Words')"), "renaming in the Name field renames the top bar's title and the nav's ring");
  // the pill editor is the one exception: Back before its title
  await p.click(".rpill:has-text('Improve')");
  await p.waitForSelector("#pillName");
  const edBand = await topBand(p);
  ok(edBand.inHead === 1 && edBand.band.join() === "Back to Words,closeBtn", "the pill editor's top band: Back and the window's × only: " + JSON.stringify(edBand));
  await p.close();

  // 10. The shared components (design-core): each group is one component, with one set of classes
  const css = fs.readFileSync(path.join(root, "settings", "settings.css"), "utf8").replace(/\r\n/g, "\n").replace(/\/\*[\s\S]*?\*\//g, "");
  const left = [/\.btn\.dashed\b/, /\.btn\.bare\b/, /(^|[\s,}])\.close\b/m, /\.gch-b\b/, /\.chip-grid \.chip\b/, /\.chip\.on\b/, /\.chip\.apps-b\b/, /\.choice\b/, /\.preset\b/,
    /\.gest-b\b/, /\.flag\b/, /\.fl-t\b/, /\.pc-seg( \.seg-b)?\s*\{/, /\.lane-add\b/, /\.add-step\b/].filter((re) => re.test(css));
  ok(!left.length, "settings.css styles no duplicate component class: " + left.join(" "));
  p = await open();
  await warm(p);
  await p.waitForSelector(".ring-stage .rpill");
  const cls = (sel) => p.getAttribute(sel, "class");
  ok((await cls("#closeBtn")) === "icon-btn fill", "the window's × is an .icon-btn.fill: " + (await cls("#closeBtn")));
  await p.click(".when-edit");
  ok(/\bbtn ghost sm\b/.test(await cls(".when-pane .gest-b")) && !(await p.$(".btn.dashed, .dashed")), "an add action (+ Gesture) is a ghost button; no dashed button left");
  ok((await p.$$eval(".when-pane .apps-b", (e) => e.length === 2 && e.every((x) => x.matches(".dd.inline") && !x.matches(".chip, .on")))), "the trigger's apps pickers (the rule's, Not in) are plain dropdowns, as its other rows'");
  await p.keyboard.press("Escape");
  ok((await p.$eval(".pane-tabs .seg-ind", (e) => getComputedStyle(e).backgroundColor)) === "rgba(255, 255, 255, 0.2)", "the picked segment is white 20 %, not the accent");
  await p.click(".pane-tabs .seg-b:has-text('Edit ring')");
  await p.waitForSelector(".lk-motion .chip");
  const sw = await box(p, ".lk .switch");
  ok(sw.w === 38 && sw.h === 22, "a switch is 38 x 22: " + JSON.stringify(sw));
  ok((await p.$eval(".lk-motion .chip[aria-checked='true']", (e) => getComputedStyle(e).backgroundColor)) === "rgb(238, 234, 227)", "a picked chip in a grid is the one .chip's accent");
  ok(await p.$eval(".lk-forms", (e) => e.children.length > 0 && [...e.children].every((c) => c.matches("button.mode-card"))), "the layouts are choice cards");
  await p.click(".rpill:has-text('Improve')");
  await p.waitForSelector("#pillName");
  await p.mouse.move(0, 0);
  ok(await p.$$eval(".ed-steps .add-step, .ed-steps .gap-add", (e) => e.length > 1 && e.every((b) => b.matches(".icon-btn.round") && b.getBoundingClientRect().width === 24)), "the flow's + buttons are 24 px .icon-btn.round");
  ok(await p.$$eval(".ed-steps .step-head > :is(.grip, .st-go, .icon-btn.danger)", (e) => e.length && e.every((b) => b.matches(".icon-btn.sm"))), "a card's hover controls are .icon-btn.sm");
  await p.click(".ed-steps .lane[data-side='yes'] .step-main");
  ok(await p.$$eval(".insp .flags > *", (e) => e.length > 1 && e.every((r) => r.matches(".switch-row"))) && !(await p.$(".flag, .fl-t")), "an Ask AI's switches (in the chat panel) are switch rows; no .flag left");
  await p.locator(".ed-steps .lane[data-side='yes'] .step-main").nth(1).click();
  ok(await p.$eval(".insp .more-b", (e) => e.matches(".btn.ghost.sm")), "More options is a ghost button");
  ok(await p.$$eval(".pill-panel .dtok, .insp .tpl-edit [contenteditable=false]", (e) => e.length > 1 && e.every((t) => t.matches(".token"))) && !(await p.$(".tok, .vchip")), "data and template tokens are one .token");
  await nav(p, "Models");
  await p.click(".models-sec > .btn:has-text('Add model')");
  ok(await p.$$eval(".modal [role=radiogroup][aria-label=Provider] > *", (e) => e.length > 3 && e.every((c) => c.matches("button.mode-card"))) && !(await p.$(".choice")), "the model dialog's providers are choice cards");
  const mod = await p.$eval(".modal", (e) => { const s = getComputedStyle(e); return [s.borderRadius, s.borderTopWidth, s.backgroundColor].join(); });
  ok(mod === "20px,0px,rgb(29, 59, 63)", "the modal: a panel's material over the sky, radius 20, no border (its shadow draws the rim): " + mod);
  const head = await p.$eval(".modal .modal-head h2", (e) => { const s = getComputedStyle(e); return [e.textContent, s.fontSize, s.fontWeight, /Geist/.test(s.fontFamily)].join(); });
  ok(head === "Add a model,18px,600,true", "the model dialog's head: a Geist 18/600 title: " + head);
  ok(await p.$eval(".modal .modal-foot", (f) => { const b = [...f.querySelectorAll(".btn")], r = f.getBoundingClientRect(); return getComputedStyle(f).justifyContent === "flex-end" && b.at(-1).matches(".primary") && r.right - b.at(-1).getBoundingClientRect().right === 0; }),
    "its foot: buttons right-aligned, the primary last");
  await p.keyboard.press("Escape");
  await p.waitForSelector(".modal", { state: "detached" });
  const dd = await p.$eval("#modInsp .dd", (e) => { const s = getComputedStyle(e); return [Math.round(e.getBoundingClientRect().height), s.backgroundColor, s.borderTopWidth].join(); });
  ok(dd === "30,rgba(255, 255, 255, 0.08),0px", "a dropdown is 30 px on --s3, no border: " + dd);
  await p.click("#modInsp .dd");
  ok(await p.$$eval(".popup .opt", (e) => e.length > 0 && e.every((o) => Math.round(o.getBoundingClientRect().height) === 34)) && !(await p.$(".item")), "the one list's rows are 34 px .opt");
  await p.keyboard.press("Escape");
  ok((await p.$eval(".lg", (e) => getComputedStyle(e).backgroundColor)) === "rgba(255, 255, 255, 0.04)", "a list group is --s0");
  await nav(p, "Rings");
  await p.click("#nav .nav-ring:has-text('Text')");
  await p.click(".pane-tabs .seg-b:has-text('Add pill')");
  ok(await p.$eval(".shelf .search", (e) => Math.round(e.getBoundingClientRect().height) === 36 && !!e.querySelector("input:not(.input)")) && !(await p.$(".sh-search, .dd-find, .srch2")), "the shelf's search is the one 36 px .search");
  ok(await p.$eval(".ix > .progress > i", () => true) && !(await p.$(".ix-bar, .b-bar, .b-fill")), "the indexing bar is the one .progress");
  await p.close();
  const js = fs.readFileSync(path.join(root, "settings", "steps.js"), "utf8");
  ok(!/h\('li\.(act|ask)-row/.test(js) && /h\('li\.lrow\.act-row/.test(js) && /h\('li\.lrow\.ask-row\.ch-row/.test(js), "Record and replay's, Ask me's and Sort into's rows are .lrow");
  const gone2 = [/\.tok\b/, /\.vchip\b/, /\.item\b/, /\.sh-search\b/, /\.dd-find\b/, /\.ix-bar\b/, /\.b-bar\b/, /\.dd\.(when-kind|when-what|act-speed|act-which)\b/, /#f0c46b/i].filter((re) => re.test(css));
  ok(!gone2.length, "settings.css styles no duplicate control class: " + gone2.join(" "));
  const hovers = css.split("inset 0 0 0 999px var(--hover)").length - 1;
  ok(hovers === 1 && css.includes(":not(:disabled):hover {\n  box-shadow: var(--rim-sh, 0 0 transparent), inset 0 0 0 999px var(--hover);") && !/o-chip:hover/.test(css)
    && /:where\(\.nav-b[^{]*button\.token[^{]*\.pill-panel\.editor \.step-head, \.rpill\.ed-pill\):not\(:disabled\):hover \{/.test(css),"hover is one rule: the editor's data chip (a button.token), step cards and pill take it too: " + hovers);

  ok(errors.length === 0, "no page errors: " + errors.join(" | "));
  await browser.close();
  console.log(`settings-pages: ${n} checks passed`);
})().catch((e) => { console.error(e); process.exit(1); });
