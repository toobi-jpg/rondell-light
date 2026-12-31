// Rondell Light (src/brand.rs LIGHT, shell.js fitLight): the pages offer no file search, and Rondell's own still do.
// node tests/light.test.js [out dir]
const fs = require("fs");
const path = require("path");
const { chromium } = require(process.env.PLAYWRIGHT || "playwright");
const { launch } = require("./lib/browser");
const settingsPage = require("./lib/settings-page");
const goSection = async (p, name) => { await p.click("#nav .nav-b:has-text('Settings')"); await p.click(`#nav .nav-ring:has-text('${name}')`); };
const out = process.argv[2] || path.join(__dirname, "out");
let n = 0;
const ok = (c, m) => { if (!c) { console.error("FAIL: " + m); process.exit(1); } n++; };

(async () => {
  fs.mkdirSync(out, { recursive: true });
  const browser = await launch(chromium, { fast: true });
  const errors = [];
  const { open } = settingsPage(browser, errors, out);
  for (const light of [true, false]) {
    const p = await open({ light }), what = light ? "Rondell Light" : "Rondell", want = light ? 0 : 1;
    const is = (count, m) => ok(want ? count >= 1 : count === 0, `${what}: ${m} (${count})`);
    is(await p.locator(".sh-list :text-is('Find files')").count(), "Find files on the Add pill tab");
    ok(await p.locator(".sh-list :text-is('Bookmarks')").count(), `${what}: the other cards stay`);
    const has = await p.evaluate(() => ({ order: STEP_ORDER.includes("files"), groups: STEP_GROUPS.some(([, t]) => t.includes("files")), recipe: RECIPES.some((r) => r.id === "find_files"),
      welcome: WL_STEPS.includes("files"), uses: BUILTIN_USES.some((u) => /Find files/.test(u.text)), rules: BUILTIN_USES.some((u) => u.text === "Used for rules"),
      agent: STEP_ORDER.filter((t) => STEPS[t]).length, note: STEPS.files.title }));
    for (const k of ["order", "groups", "recipe", "welcome", "uses"]) ok(has[k] === !light, `${what}: Find files in ${k}`);
    ok(has.rules && has.agent > 25 && has.note === "Find files", `${what}: the rest of the lists stay`);
    const ink = await p.evaluate(() => { const l = document.querySelector("#titlebar .lockup"), g = l.querySelector(":scope svg > g"), stops = [...document.querySelectorAll("#ember stop")].map((s) => s.getAttribute("stop-color"));
      return { ring: getComputedStyle(g).fill, stroke: getComputedStyle(g).stroke, word: getComputedStyle(l.querySelector(":scope > path")).fill, color: getComputedStyle(l).color, stops }; });
    const brand = fs.readFileSync(path.join(__dirname, "..", "tools", "brand.js"), "utf8");
    ok(light ? /#ember/.test(ink.ring) && /#ember/.test(ink.stroke) && ink.stops.length === 2 && ink.stops.every((c) => brand.includes(c)) : ink.ring === ink.color && !ink.stops.length, `${what}: the ring in the lockup ${light ? "in the app icon's ember" : "in the words' ink"}: ${JSON.stringify(ink)}`);
    // "light" beside the lockup: a save shows only its check there, "Couldn't save" takes the word's place
    const word = await p.evaluate(() => { const s = document.querySelector("#saved"), w = document.querySelector("#titlebar .lockup + .brand-light"), at = (e) => e.getBoundingClientRect(), on = () => w.checkVisibility();
      onSaved({ ok: true }); const saved = { on: on(), gap: at(s).left - at(w).right, w: at(s).width, text: s.textContent }; saveFailed("x");
      const err = { on: on(), w: at(s).width, fits: at(s).right <= at(document.querySelector("#titlebar")).right }; onSaved({ ok: true }); return { saved, err }; });
    ok(word.saved.on === light && word.saved.text === "Saved" && !word.err.on && word.err.fits && word.err.w > 60, `${what}: "light" is ${light ? "" : "not "}beside the lockup: ${JSON.stringify(word)}`);
    ok(light ? word.saved.w === 12 && word.saved.gap > 20 : word.saved.w > 40, `${what}: a save shows ${light ? "only its check" : "Saved"}`);
    ok(ink.word === ink.color, `${what}: the lockup's words keep their ink`);
    ok(!light || (await p.evaluate(() => !document.querySelector("#ember").closest("#titlebar, .wl"))), "the ember is outside the title bar, which the welcome window hides");
    await goSection(p, "About");
    is(await p.locator("#nav .nav-ring:has-text('File search')").count(), "the File search page in the nav");
    ok((await p.locator("body").innerText()).includes("Rondell Light 0.1.0") === light, `${what}: About's version`);
    ok(!(await p.locator(".side-foot .ix").isVisible()), `${what}: no indexing row while file search is off`);
    await p.close();
  }
  const asset = fs.readFileSync(path.join(__dirname, "..", "assets", "light", "word.svg"), "utf8"), html = fs.readFileSync(path.join(__dirname, "..", "settings", "index.html"), "utf8");
  ok(html.includes('<svg class="brand-light"') && html.includes(asset.trim().slice(asset.indexOf(">") + 1)), "index.html's \"light\" matches assets/light/word.svg (copy it again after node tools/brand.js)");
  ok(!errors.length, "page errors: " + errors.join(" | "));
  await browser.close();
  console.log(`${n} checks passed`);
})().catch((e) => { console.error(e); process.exit(1); });
