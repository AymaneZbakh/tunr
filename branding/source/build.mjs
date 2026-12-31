// Rebuilds the whole brand pack. Needs a Chromium browser to draw PNGs and the PDF:
//   node branding/source/build.mjs "C:/path/to/chrome.exe" [preview folder]
import { spawn } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { contrast, guidelines } from "./guidelines.mjs";
import { C, VERSIONS, animated, banner, icon, mark, wordmark } from "./shapes.mjs";

const [chrome, preview] = process.argv.slice(2);
if (!chrome) throw new Error("Give the path of a Chromium browser.");
const out = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(out, "..");
const save = (name, data) => {
  const path = join(out, name);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, data);
};

// ---- A private, headless browser -------------------------------------------------
const profile = mkdtempSync(join(tmpdir(), "tunr-brand-"));
const browser = spawn(chrome, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--disable-extensions", "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
const wsUrl = await new Promise((resolve, reject) => {
  let text = "";
  browser.stderr.on("data", (d) => {
    text += d;
    const m = text.match(/ws:\/\/\S+/);
    if (m) resolve(m[0]);
  });
  browser.on("exit", () => reject(new Error("The browser closed.")));
  setTimeout(() => reject(new Error("The browser did not start.")), 30000).unref();
});
const ws = new WebSocket(wsUrl);
await new Promise((r) => ws.addEventListener("open", r, { once: true }));
let id = 0;
const waiting = new Map();
ws.addEventListener("message", (e) => {
  const m = JSON.parse(e.data);
  waiting.get(m.id)?.(m);
  waiting.delete(m.id);
});
let sessionId;
const send = (method, params = {}) =>
  new Promise((resolve, reject) => {
    waiting.set(++id, (m) => (m.error ? reject(new Error(method + ": " + m.error.message)) : resolve(m.result)));
    ws.send(JSON.stringify({ id, method, params, sessionId }));
  });
const { targetId } = await send("Target.createTarget", { url: "about:blank" });
sessionId = (await send("Target.attachToTarget", { targetId, flatten: true })).sessionId;
const { frameTree } = await send("Page.getFrameTree");
const load = async (html) => {
  await send("Page.setDocumentContent", { frameId: frameTree.frame.id, html });
  await send("Runtime.evaluate", { expression: "document.fonts.ready.then(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))))", awaitPromise: true });
};
async function png(svg, w, h) {
  await send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false });
  await send("Emulation.setDefaultBackgroundColorOverride", { color: { r: 0, g: 0, b: 0, a: 0 } });
  await load(`<style>*{margin:0}svg{display:block;width:${w}px;height:${h}px}</style>${svg}`);
  return Buffer.from((await send("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: w, height: h, scale: 1 } })).data, "base64");
}

// ---- Logo ------------------------------------------------------------------------
for (const v of Object.keys(VERSIONS)) {
  save(`logo/wordmark/tunr-wordmark-${v}.svg`, wordmark(v));
  for (const w of [600, 1200, 2400]) save(`logo/wordmark/png/tunr-wordmark-${v}-${w}.png`, await png(wordmark(v), w, Math.round((w * 146) / 380)));
  save(`logo/mark/tunr-mark-${v}.svg`, mark(v));
  for (const h of [512, 1024]) save(`logo/mark/png/tunr-mark-${v}-${h}.png`, await png(mark(v), Math.round((h * 74) / 146), h));
}
save("logo/motion/tunr-wordmark-animated.svg", animated());

// ---- Icon ------------------------------------------------------------------------
const icons = {};
for (const s of [16, 20, 24, 32, 40, 48, 64, 128, 256, 512, 1024]) {
  icons[s] = await png(icon({ small: s <= 48 }), s, s);
  save(`icon/png/tunr-icon-${s}.png`, icons[s]);
}
save("icon/tunr-icon.svg", icon());
save("icon/tunr-icon-small.svg", icon({ small: true }));
save("icon/favicon.svg", icon({ small: true }));
function ico(sizes) {
  const head = Buffer.alloc(6 + 16 * sizes.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(sizes.length, 4);
  let at = head.length;
  sizes.forEach((s, i) => {
    const o = 6 + 16 * i;
    head[o] = head[o + 1] = s === 256 ? 0 : s;
    head.writeUInt16LE(1, o + 4);
    head.writeUInt16LE(32, o + 6);
    head.writeUInt32LE(icons[s].length, o + 8);
    head.writeUInt32LE(at, o + 12);
    at += icons[s].length;
  });
  return Buffer.concat([head, ...sizes.map((s) => icons[s])]);
}
save("icon/favicon.ico", ico([16, 32, 48]));
// 32 first: Tauri takes the first picture for the window's own icon.
const windows = ico([32, 16, 20, 24, 40, 48, 64, 128, 256]);
save("icon/tunr.ico", windows);
copyFileSync(join(repo, "src-tauri/icons/icon.icns"), join(out, "icon/tunr.icns"));
// The app's own icon is the same file.
for (const [name, data] of [["icon.ico", windows], ["32x32.png", icons[32]]]) {
  const path = join(repo, "src-tauri/icons", name);
  // Left alone when unchanged: a running `tauri dev` restarts the app on any write.
  if (!readFileSync(path).equals(data)) writeFileSync(path, data);
}

// ---- Pictures --------------------------------------------------------------------
save("social/tunr-profile-picture-1024.png", await png(icon({ square: true }), 1024, 1024));
for (const [name, w, h, o] of [
  ["social/tunr-banner-1500x500", 1500, 500, { logo: 140 }],
  ["social/tunr-link-preview-1200x630", 1200, 630, { logo: 170, x: 110 }],
  ["social/tunr-repository-1280x640", 1280, 640, { logo: 170, x: 118 }],
  ["wallpaper/tunr-desktop-3840x2160", 3840, 2160, { logo: 300 }],
  ["wallpaper/tunr-phone-1440x3120", 1440, 3120, { logo: 190 }],
]) {
  save(name + ".png", await png(banner(w, h, o), w, h));
}

// ---- Colour ----------------------------------------------------------------------
const palette = [
  ["Night", "night", C.night],
  ["Graphite", "graphite", C.graphite],
  ["Bone", "bone", C.bone],
  ["Gold", "gold", C.gold],
  ["Deep gold", "deep-gold", C.deep],
];
const parts = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
save("colour/tunr-colours.css", `:root {\n${palette.map(([, k, h]) => `  --tunr-${k}: ${h.toLowerCase()};`).join("\n")}\n}\n`);
save("colour/tunr-colours.json", JSON.stringify(Object.fromEntries(palette.map(([n, k, h]) => [k, { name: n, hex: h, rgb: parts(h) }])), null, 2) + "\n");
save("colour/tunr-colours.gpl", `GIMP Palette\nName: TUNR\nColumns: 5\n#\n${palette.map(([n, , h]) => parts(h).map((x) => String(x).padStart(3)).join(" ") + "\t" + n).join("\n")}\n`);
const ase = [Buffer.from("ASEF"), Buffer.from([0, 1, 0, 0, 0, 0, 0, palette.length])];
for (const [n, , h] of palette) {
  const name = Buffer.from(n + "\0", "utf16le").swap16();
  const b = Buffer.alloc(2 + name.length + 4 + 12 + 2);
  b.writeUInt16BE(n.length + 1, 0);
  name.copy(b, 2);
  b.write("RGB ", 2 + name.length);
  parts(h).forEach((v, i) => b.writeFloatBE(v / 255, 2 + name.length + 4 + 4 * i));
  const head = Buffer.alloc(6);
  head.writeUInt16BE(1, 0);
  head.writeUInt32BE(b.length, 2);
  ase.push(head, b);
}
save("colour/tunr-colours.ase", Buffer.concat(ase));

// ---- Type ------------------------------------------------------------------------
const manrope = join(repo, "node_modules/@fontsource-variable/manrope");
mkdirSync(join(out, "type"), { recursive: true });
for (const set of ["latin", "latin-ext"]) copyFileSync(join(manrope, `files/manrope-${set}-wght-normal.woff2`), join(out, `type/manrope-${set}-variable.woff2`));
copyFileSync(join(manrope, "LICENSE"), join(out, "type/OFL-LICENSE.txt"));

// ---- Guidelines ------------------------------------------------------------------
const font = "data:font/woff2;base64," + readFileSync(join(manrope, "files/manrope-latin-wght-normal.woff2")).toString("base64");
await send("Emulation.setDeviceMetricsOverride", { width: 1600, height: 900, deviceScaleFactor: 1, mobile: false });
await load(guidelines(font));
const pages = (await send("Runtime.evaluate", { expression: `document.querySelectorAll('.sheet').length`, returnByValue: true })).result.value;
const over = await send("Runtime.evaluate", {
  expression: `JSON.stringify([...document.querySelectorAll('.sheet')].flatMap((s,i)=>{const b=s.getBoundingClientRect();return [...s.querySelectorAll('p,figcaption,td,th,h2,h3,.val')].filter(e=>{const r=e.getBoundingClientRect();return r.bottom>b.bottom-56||r.right>b.right-40||e.scrollWidth>e.clientWidth+1}).map(e=>[i+1,e.textContent.slice(0,40)])}))`,
  returnByValue: true,
});
console.log("text out of place:", over.result.value);
if (preview) {
  for (let i = 0; i < pages; i++) {
    const s = await send("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 900 * i, width: 1600, height: 900, scale: 0.5 }, captureBeyondViewport: true });
    writeFileSync(join(preview, `p${i + 1}.png`), Buffer.from(s.data, "base64"));
  }
}
const pdf = await send("Page.printToPDF", { printBackground: true, preferCSSPageSize: true });
save("TUNR brand guidelines.pdf", Buffer.from(pdf.data, "base64"));
console.log("pages", pages, "| contrast: bone", contrast(C.bone, C.night).toFixed(2), "gold", contrast(C.gold, C.night).toFixed(2), "deep on bone", contrast(C.deep, C.bone).toFixed(2));

const closed = new Promise((r) => browser.once("exit", r));
sessionId = undefined;
await send("Browser.close").catch(() => undefined);
await Promise.race([closed, new Promise((r) => setTimeout(r, 5000))]);
try {
  rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
} catch {
  // A leftover temporary folder is harmless.
}
process.exit(0);
