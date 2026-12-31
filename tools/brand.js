// Rondell's logo files, all generated, never edited by hand: node tools/brand.js
//   assets/brand/ring.svg            the ring of pills, the upper-left ones at 80 % so it seems to tilt away
//   assets/brand/lockup-app.svg      the name as a logo, at 24 px, as outlines: "r", the ring turned 45° as the "o", "ndell" in Lora 500
//   assets/rondell.ico, rondell.png    the app icon: the ring on a dark tile
//   assets/tray-dark.ico, tray-light.ico   the tray icon on a dark / light taskbar: the ring alone
//   assets/light/word.svg            "light" beside Rondell Light's lockup, on its baseline, as outlines in Lora 500
//   assets/light/rondell-light.ico, rondell-light.png   Rondell Light's app icon: the ring in ember on a near-black tile
// The ring is RING below. The app ships no Lora (its licence: assets/brand/Lora-OFL.txt): Chromium prints the words to a
// PDF, which carries Lora 500's glyphs as Type 3 outlines, and those become the lockup's paths. Icons are rendered by
// Chromium and packed as PNG-in-ICO.
const fs = require("fs");
const path = require("path");
const zlib = require("zlib");
const root = path.join(__dirname, "..");
const { chromium } = require(process.env.PLAYWRIGHT || path.join(root, "tests", "node_modules", "playwright"));

const T1 = "#edebe7"; // design-core --t1
const RING = "M329.26 102.1L331.84 132.95A31 31 0 0 0 393.62 127.77L391.04 96.92A31 31 0 0 0 329.26 102.1ZM312.55 202.8L279.78 253.95A31 31 0 0 0 331.98 287.4L364.75 236.25A31 31 0 0 0 312.55 202.8ZM218.53 311.19L172.36 336.22A31 31 0 0 0 201.9 390.73L248.08 365.7A31 31 0 0 0 218.53 311.19ZM111.89 344.81L89.6 337.38A31 31 0 0 0 69.99 396.2L92.27 403.63A31 31 0 0 0 111.89 344.81ZM66.48 305.12L63.89 274.27A31 31 0 0 0 2.11 279.45L4.69 310.3A31 31 0 0 0 66.48 305.12ZM83.19 204.42L115.96 153.27A31 31 0 0 0 63.75 119.82L30.98 170.97A31 31 0 0 0 83.19 204.42ZM177.2 96.03L223.38 71A31 31 0 0 0 193.83 16.49L147.65 41.52A31 31 0 0 0 177.2 96.03ZM283.85 62.41L306.13 69.84A31 31 0 0 0 325.75 11.02L303.46 3.59A31 31 0 0 0 283.85 62.41Z";
const PILLS = RING.split(/(?=M)/); // clockwise from the upper right; 4-7 are the upper left
const [RW, RH] = [395.73, 407.22];
const LORA = path.join(root, "assets", "brand", "Lora-VariableFont_wght.woff2");   // the logo's face (OFL: assets/brand/Lora-OFL.txt)
const out = (...p) => path.join(root, "assets", ...p);
const n = (v) => +v.toFixed(2);

// The ring as SVG: stroke (viewBox units) thickens the pills, shade puts the upper left at 80 %; px: a square of that
// size (the ring centred), else its own box
function ring({ stroke = 0, shade = true, color = "currentColor", px } = {}) {
  const p = stroke / 2;
  const box = `${n(-p)} ${n(-p)} ${n(RW + stroke)} ${n(RH + stroke)}`;
  const size = px ? ` width="${px}" height="${px}"` : "";
  const st = stroke ? ` stroke="${color}" stroke-width="${stroke}" stroke-linejoin="round"` : "";
  const group = (list, o) => `<g${o < 1 ? ` opacity="${o}"` : ""}>${list.map((d) => `<path d="${d}"/>`).join("")}</g>`;
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${box}"${size}><g fill="${color}"${st}>`
    + (shade ? group(PILLS.slice(0, 4), 1) + group(PILLS.slice(4), 0.8) : group(PILLS, 1)) + `</g></svg>`;
}
// At a given pixel size: from 24 px up shaded; 16 and 20 px drop the shading and thicken the pills
const ringAt = (px, color) => ring({ px, color, shade: px >= 24, stroke: px <= 12 ? 26 : px <= 20 ? 24 : px <= 28 ? 12 : 8 });

// --- Glyphs from a PDF: Chromium's Type 3 font for the lockup face ---

function pdfObjects(buf) {
  const s = buf.toString("latin1"), objs = {};
  for (const m of s.matchAll(/(\d+) 0 obj([\s\S]*?)endobj/g)) {
    const body = m[2], at = body.indexOf("stream");
    let data = null;
    if (at >= 0) {
      let start = m.index + m[0].indexOf("stream") + 6;
      if (s[start] === "\r") start++;
      if (s[start] === "\n") start++;
      data = buf.subarray(start, start + +/\/Length (\d+)/.exec(body)[1]);
      if (/FlateDecode/.test(body.slice(0, at))) data = zlib.inflateSync(data);
      data = data.toString("latin1");
    }
    objs[m[1]] = { dict: at >= 0 ? body.slice(0, at) : body, data };
  }
  return objs;
}

// The words on the page as SVG path data in CSS px: each glyph's outline moved to where Chromium set it
function pdfText(buf) {
  const objs = pdfObjects(buf);
  const fonts = {};
  for (const [id, o] of Object.entries(objs)) {
    if (!/\/Subtype \/Type3/.test(o.dict)) continue;
    const first = +/\/FirstChar (\d+)/.exec(o.dict)[1];
    const widths = /\/Widths \[([^\]]*)\]/.exec(o.dict)[1].trim().split(/\s+/).map(Number);
    const procs = {};
    const cp = /\/CharProcs (\d+) 0 R/.exec(o.dict);
    const cpDict = cp ? objs[cp[1]].dict : /\/CharProcs <<([\s\S]*?)>>/.exec(o.dict)[1];
    // a code's glyph: the Encoding's Differences name it when Chromium split the font in two (codes 0…n, names /g<glyph id>)
    const named = {}, diff = /\/Differences \[([^\]]*)\]/.exec(o.dict);
    if (diff) { let c = 0; for (const t of diff[1].trim().split(/\s+/)) { if (/^\d+$/.test(t)) c = +t; else named[t.slice(1)] = [...(named[t.slice(1)] || []), c++]; } }
    for (const [, name, ref] of cpDict.matchAll(/\/(g?[0-9A-Fa-f]+) (\d+) 0 R/g)) for (const c of named[name] || [parseInt(name.replace(/^g/, ""), 16)]) procs[c] = objs[ref].data;
    fonts[id] = { first, widths, procs };
  }
  const page = Object.values(objs).find((o) => /\/Type \/Page\b/.test(o.dict));
  const contents = objs[/\/Contents (\d+) 0 R/.exec(page.dict)[1]].data;
  const fontRefs = Object.fromEntries([...page.dict.matchAll(/\/(F\d+) (\d+) 0 R/g)].map((m) => [m[1], m[2]]));
  let d = "", font = null, size = 0, x = 0, y = 0, lineX = 0, tc = 0;
  const glyph = (code) => {
    const proc = font.procs[code] || "";
    const k = size / 1000, nums = [];
    for (const tok of proc.split(/\s+/)) {
      if (!tok) continue;
      if (/^-?[\d.]+$/.test(tok)) { nums.push(+tok); continue; }
      const pt = (i) => `${n(x + nums[i] * k)} ${n(y + nums[i + 1] * k)}`;
      if (tok === "m") d += `M${pt(0)}`;
      else if (tok === "l") d += `L${pt(0)}`;
      else if (tok === "c") d += `C${pt(0)} ${pt(2)} ${pt(4)}`;
      else if (tok === "h") d += "Z";
      nums.length = 0;
    }
    x += (font.widths[code - font.first] || 0) * k + tc;
  };
  // Operands pile up until their operator
  let a = [];
  for (const [tok] of contents.matchAll(/<[0-9A-Fa-f]*>|[^\s<>\[\]]+/g)) {
    if (/^[/<\-\d.]/.test(tok)) { a.push(tok); continue; }
    const op = tok;
    if (op === "Tf") { font = fonts[fontRefs[a[0].slice(1)]]; size = +a[1]; }
    else if (op === "Tm") { [x, y] = [+a[4], +a[5]]; lineX = x; }
    else if (op === "Td") { lineX += +a[0]; x = lineX; y += +a[1]; }
    else if (op === "Tc") tc = +a[0];
    else if (op === "Tj" || op === "TJ") {
      // TJ (a kerned run): strings, and between them numbers that move the next glyph back (thousandths of the size)
      for (const t of a) {
        if (t[0] !== "<") { x -= +t * size / 1000; continue; }
        const hex = t.slice(1, -1);
        const wide = hex.length % 4 === 0 && Object.keys(font.procs).some((c) => +c > 255);
        for (let i = 0; i < hex.length; i += wide ? 4 : 2) glyph(parseInt(hex.slice(i, i + (wide ? 4 : 2)), 16));
      }
    }
    a = [];
  }
  return d;
}

// A lockup: the page lays it out (the ring a placeholder box), the PDF gives the words' outlines, the box the ring's place.
// turn: the ring in its own viewBox, the stroke overflowing it, turned
// that many degrees about its centre (outside the ring's svg, so `.lockup svg` stays the plain ring: the welcome's tray)
async function lockup(page, html, stroke, { file = LORA, turn = 0 } = {}) {
  const font = "data:font/woff2;base64," + fs.readFileSync(file).toString("base64");
  await page.setContent(`<style>@font-face{font-family:S;src:url(${font}) format("woff2");font-weight:100 800}
    *{margin:0}body{background:#fff;color:#000}#w{display:inline-flex;position:absolute;left:0;top:0}#ring{display:inline-block}</style>${html}`);
  await page.evaluate(() => document.fonts.ready);
  const [w, r] = await page.evaluate(() => [document.getElementById("w"), document.getElementById("ring")]
    .map((e) => { const b = e?.getBoundingClientRect(); return b && [b.left, b.top, b.width, b.height]; }));
  const d = pdfText(await page.pdf({ width: "1200px", height: "400px", pageRanges: "1" }));
  const svg = (kids) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${n(w[2])} ${n(w[3])}" width="${n(w[2])}" height="${n(w[3])}">${kids}<path fill="currentColor" d="${d}"/></svg>\n`;
  if (!r) return svg("");
  const p = turn ? 0 : stroke / 2, box = `x="${n(r[0])}" y="${n(r[1])}" width="${n(r[2])}" height="${n(r[3])}" viewBox="${n(-p)} ${n(-p)} ${n(RW + 2 * p)} ${n(RH + 2 * p)}"`;
  const mark = `<svg ${box}${turn ? ' overflow="visible"' : ""}>` + ring({ stroke }).replace(/^<svg[^>]*>|<\/svg>$/g, "") + "</svg>";
  return svg(turn ? `<g transform="rotate(${turn} ${n(r[0] + r[2] / 2)} ${n(r[1] + r[3] / 2)})">${mark}</g>` : mark);
}

// --- Icons ---

async function png(page, html, px) {
  await page.setViewportSize({ width: Math.max(px, 64), height: Math.max(px, 64) });
  await page.setContent(`<style>*{margin:0}body{background:transparent}#i{width:${px}px;height:${px}px;display:grid;place-items:center}
    #i>svg{display:block}</style><div id="i">${html}</div>`);
  return page.locator("#i").screenshot({ omitBackground: true });
}
// The app icon: the ring at 58 %, turned 45° like the lockup's "o", on a #315D63 tile (radius 22 %, a white
// rim at 6 %)
const TILE = "#315D63";
const tile = (px) => `<div style="width:${px}px;height:${px}px;border-radius:22%;display:grid;place-items:center;
  background:${TILE};box-shadow:inset 0 0 0 ${Math.max(1, px / 256)}px rgba(255,255,255,.06)"><div style="transform:rotate(45deg);display:grid">${ringAt(Math.round(px * 0.58), T1)}</div></div>`;
// Rondell Light's: the same ring in ember (settings/shell.js fitLight has the same gradient), on a near-black tile
const EMBER = `<defs><linearGradient id="ember" gradientUnits="userSpaceOnUse" x1="0" y1="${RH}" x2="${RW}" y2="0"><stop offset="0" stop-color="#ff6a1a"/><stop offset="1" stop-color="#ffd2a6"/></linearGradient></defs>`;
const lightTile = (px) => `<div style="width:${px}px;height:${px}px;border-radius:22%;display:grid;place-items:center;
  background:linear-gradient(#2c2c31,#0b0b0d);box-shadow:inset 0 0 0 ${Math.max(1, px / 256)}px rgba(255,255,255,.08)"><div style="transform:rotate(45deg);display:grid">${ringAt(Math.round(px * 0.58), "url(#ember)").replace(">", ">" + EMBER)}</div></div>`;

// PNG-in-ICO: a header, one directory entry per size, then the PNGs
function ico(pngs) {
  const head = Buffer.alloc(6 + 16 * pngs.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(pngs.length, 4);
  let at = head.length;
  pngs.forEach(([px, data], i) => {
    const e = 6 + 16 * i;
    head[e] = px >= 256 ? 0 : px;
    head[e + 1] = px >= 256 ? 0 : px;
    head.writeUInt16LE(1, e + 4);
    head.writeUInt16LE(32, e + 6);
    head.writeUInt32LE(data.length, e + 8);
    head.writeUInt32LE(at, e + 12);
    at += data.length;
  });
  return Buffer.concat([head, ...pngs.map(([, data]) => data)]);
}

(async () => {
  fs.mkdirSync(out("brand"), { recursive: true });
  const write = (file, data) => { fs.writeFileSync(file, data); console.log("wrote", path.relative(root, file)); };
  write(out("brand", "ring.svg"), ring() + "\n");

  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 1 });
  // "r", the ring as the "o"
  // (0.6175 em square, margins .07 / .03 em, down .043 em, turned 45°), "ndell", Lora 500 at -0.04em
  const word = (px) => `<div id="w" style="align-items:baseline;font:500 ${px}px/1 S;letter-spacing:-.04em">r<span id="ring" style="width:.6175em;height:.6175em;margin:0 .03em 0 .07em;transform:translateY(.043em)"></span>ndell</div>`;
  write(out("brand", "lockup-app.svg"), await lockup(page, word(24), 6, { file: LORA, turn: 45 }));

  const APP = [16, 20, 24, 32, 40, 48, 64, 128, 256], TRAY = [16, 20, 24, 32, 40, 48];
  const app = [];
  for (const px of APP) app.push([px, await png(page, tile(px), px)]);
  write(out("rondell.ico"), ico(app));
  write(out("rondell.png"), await png(page, tile(512), 512));
  fs.mkdirSync(out("light"), { recursive: true });
  // (the empty item gives it the lockup's height and baseline)
  write(out("light", "word.svg"), await lockup(page, `<div id="w" style="align-items:baseline;font:500 24px/1 S"><span style="width:0">&nbsp;</span><span style="font-size:15px;letter-spacing:-.02em">light</span></div>`, 0));
  const light = [];
  for (const px of APP) light.push([px, await png(page, lightTile(px), px)]);
  write(out("light", "rondell-light.ico"), ico(light));
  write(out("light", "rondell-light.png"), await png(page, lightTile(512), 512));
  for (const [name, color] of [["tray-dark.ico", "#ffffff"], ["tray-light.ico", "#1a1a1a"]]) {
    const list = [];
    for (const px of TRAY) list.push([px, await png(page, `<div style="transform:rotate(45deg);display:grid">${ringAt(px, color)}</div>`, px)]);
    write(out(name), ico(list));
  }
  await browser.close();
})();
