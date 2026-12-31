// Tests of the real, running app: the picture is a Windows window that the
// interface tests cannot see, so these ask Windows where it is.
//
//   npm run test:app                    builds a test copy, then runs everything (about five minutes)
//   npm run test:app -- --no-build      the copy built last time
//   npm run test:app -- --rounds 30     more switches between Live TV and the corner player,
//                                       to catch a fault that shows up rarely
//   npm run test:app -- --only multi    only the first run ("first"), Home ("home"), Movies, Series,
//                                       Favorites and History ("titles"), a very large library ("large"),
//                                       the main player ("player"), the glass under its controls ("glass")
//                                       or multi-view ("multi")
//
// The test copy has its own library and logins, in a temporary folder; your
// TUNR is not involved and can stay open. Leave the test window alone while it runs.
// When something is wrong, what the app looked like is saved in app-tests/results/.
import { execSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createSocket } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

import { largeLibrary } from "./large.mjs";
import { firstRun, home } from "./library.mjs";
import { provider, stream } from "./provider.mjs";
import { favoritesAndHistory, movies, series } from "./titles.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const args = process.argv.slice(2);
const rounds = args.includes("--rounds") ? Number(args[args.indexOf("--rounds") + 1]) : 6;
const only = args.includes("--only") ? args[args.indexOf("--only") + 1] : null;
const target = process.env.TUNR_APP_TEST_TARGET ?? join(root, "src-tauri", "target", "app-test");
const exe = join(target, "debug", "tunr.exe");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

if (!args.includes("--no-build")) {
  // In a folder of its own, so a TUNR started with `npm run tauri dev` is not in the way.
  execSync("npx tauri build --debug --no-bundle", { cwd: root, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: target } });
}
if (!existsSync(exe)) throw new Error(`no test copy at ${exe}: run without --no-build`);

/* -------------------------------------------------------------- the source */

// Channels of moving grey bands, as uncompressed video: nothing to install or download.
const [W, H] = [320, 180];
const clip = Buffer.concat([
  Buffer.from(`YUV4MPEG2 W${W} H${H} F5:1 Ip A1:1 C420jpeg\n`),
  ...Array.from({ length: 1500 }, (_, i) => {
    const picture = Buffer.alloc(W * H * 1.5, 128);
    for (let y = 0; y < H; y++) picture.fill(40 + ((y + i * 6) % 180), y * W, (y + 1) * W);
    return Buffer.concat([Buffer.from("FRAME\n"), picture]);
  }),
]);
/** Its first six seconds. */
const SHORT = clip.subarray(0, clip.indexOf("\n") + 1 + 30 * (6 + W * H * 1.5));
const CHANNELS = ["One", "Two", "Three", "Four"];
/** As listed: after the first comes one that never answers, so it keeps opening. */
const LISTED = [CHANNELS[0], "Silent", ...CHANNELS.slice(1)];
/** Streams being sent now: each is one of the source's connections. */
const streams = new Set();
const source = createServer((req, res) => {
  if (provider(req, res)) return;
  const base = `http://${req.headers.host}`;
  if (req.url === "/list.m3u") {
    return res.end(`#EXTM3U\n${LISTED.map((c) => `#EXTINF:-1 group-title="Test",Channel ${c}\n${base}/live/u/p/${c}.y4m\n`).join("")}`);
  }
  if (req.url.endsWith("/Silent.y4m")) return;
  const film = stream(req.url) ? SHORT : clip;
  streams.add(res);
  res.on("close", () => streams.delete(res));
  const range = /bytes=(\d+)-(\d*)/.exec(req.headers.range ?? "");
  const [from, to] = [range ? Number(range[1]) : 0, range?.[2] ? Number(range[2]) : film.length - 1];
  res.writeHead(range ? 206 : 200, {
    "content-type": "video/x-yuv4mpeg",
    "accept-ranges": "bytes",
    "content-length": to - from + 1,
    ...(range && { "content-range": `bytes ${from}-${to}/${film.length}` }),
  });
  // Like a live channel: some at once, then little faster than it plays, so a
  // connection lasts as long as something watches it.
  let at = from;
  const send = (bytes) => {
    const next = Math.min(at + bytes, to + 1);
    if (!res.writableNeedDrain) res.write(film.subarray(at, (at = next)));
    if (at > to) res.end();
  };
  send(4_000_000);
  const pace = setInterval(() => (at > to ? clearInterval(pace) : send(60_000)), 100);
  res.on("close", () => clearInterval(pace));
});
await new Promise((r) => source.listen(0, "127.0.0.1", r));
const address = `http://127.0.0.1:${source.address().port}/list.m3u`;
const debugPort = await new Promise((r) => {
  const s = createSocket().listen(0, "127.0.0.1", () => {
    const { port } = s.address();
    s.close(() => r(port));
  });
});

/* ----------------------------------------------------------------- the app */

const data = mkdtempSync(join(tmpdir(), "tunr-app-test-"));
const app = spawn(exe, {
  stdio: "ignore",
  env: {
    ...process.env,
    TUNR_DATA_DIR: data,
    TUNR_VAULT: "memory",
    WEBVIEW2_USER_DATA_FOLDER: join(data, "webview"),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${debugPort}`,
  },
});
const helper = spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(here, "windows.ps1"), "-ProcessId", String(app.pid)]);
const answers = createInterface({ input: helper.stdout });
let lines = [];
let answered = () => {};
answers.on("line", (l) => {
  if (l !== "END") return lines.push(l);
  answered(lines);
  lines = [];
});
const ask = (question) =>
  new Promise((r) => {
    answered = r;
    helper.stdin.write(`${question}\n`);
  });

class Interrupted extends Error {}

/** Where the main window, the picture and its controls are: [x, y, width, height] on screen. */
async function windows() {
  const rows = (await ask("list")).map((l) => {
    const [kind, title, x, y, w, h, shown, minimized, id] = l.split("~");
    return { kind, title, box: [x, y, w, h].map(Number), shown: shown === "1", minimized: minimized === "1", id };
  });
  const main = rows.find((r) => r.title === "TUNR");
  if (!main) throw new Error("the app has no window (did it close?)");
  if (main.minimized) throw new Interrupted(`the test window was minimized (in front: ${await ask("front")})`);
  return {
    glass: rows.filter((r) => r.kind === "TunrPlayerBackdrop" && r.shown).map((r) => r.box),
    main,
    picture: rows.find((r) => r.kind === "TunrVideoSurface"),
    pictures: rows.filter((r) => r.kind === "TunrVideoSurface" && r.shown),
    controls: rows.find((r) => r.title.includes("player overlay")),
    popOut: rows.find((r) => r.kind === "TunrPictureInPicture" && r.shown),
  };
}

let messages = 0;
/** Runs `expression` in the main page, or in the window of the player's controls. */
async function inPage(expression, controls = false) {
  const pages = await (await fetch(`http://127.0.0.1:${debugPort}/json`)).json();
  const page = pages.find((p) => p.type === "page" && p.url.startsWith("http://tauri.localhost") && p.url.includes("overlay") === controls);
  if (!page) throw new Error(controls ? "the player's controls have no window" : "the app has no page");
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r, no) => ((socket.onopen = r), (socket.onerror = no)));
  try {
    const id = ++messages;
    const reply = new Promise((r) => (socket.onmessage = (e) => JSON.parse(e.data).id === id && r(JSON.parse(e.data))));
    socket.send(JSON.stringify({ id, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true } }));
    const { result } = await reply;
    if (result.exceptionDetails)
      throw new Error(result.exceptionDetails.exception?.description ?? JSON.stringify(result.exceptionDetails.exception?.value));
    return result.result.value;
  } finally {
    socket.close();
  }
}
const invoke = (command, params = {}, controls = false) =>
  inPage(
    `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)}, ${JSON.stringify(params)}).catch((e) => { throw new Error(${JSON.stringify(command)} + ": " + JSON.stringify(e)) })`,
    controls,
  );
/** What the buttons of the player's controls do. */
const press = (action) => invoke("plugin:event|emit", { event: "player://layout", payload: action }, true);
/** Clicks the first button (or row) with a line that starts with `text`. */
async function click(text) {
  const hit = await until(() =>
    inPage(`(() => {
      const all = [...document.querySelectorAll("button, a, [role=button], [role=row], [role=option], [role=tab]")];
      const e = all.find((b) => (b.innerText || b.ariaLabel || "").split("\\n").some((l) => l.trim().startsWith(${JSON.stringify(text)})));
      e?.click();
      return !!e;
    })()`),
  );
  if (!hit) throw new Error(`nothing called “${text}” to click`);
}
async function until(check, ms = 5000) {
  for (const end = Date.now() + ms; ; await sleep(100)) {
    const found = await check();
    if (found || Date.now() > end) return found;
  }
}

/* -------------------------------------------------------------- the checks */

const near = (a, b, by = 3) => !!a && !!b && a.every((v, i) => Math.abs(v - b[i]) <= by);
const together = (w) => w.picture?.shown && w.controls?.shown && near(w.picture.box, w.controls.box);
/** Space between the picture and the bottom-right corner of the main window. */
const gaps = ({ main: { box: m }, picture: { box: p } }) => [m[0] + m[2] - p[0] - p[2], m[1] + m[3] - p[1] - p[3]];
const cornered = (w) => together(w) && gaps(w).every((g) => g > 0 && g < 70) && w.picture.box[2] < w.main.box[2] / 2;
/** The picture's place counted from the main window, which may move. */
const inside = (w) => [w.picture.box[0] - w.main.box[0], w.picture.box[1] - w.main.box[1], w.picture.box[2], w.picture.box[3]];

const failures = [];
/** `right` must become true within 2.5 s and still be half a second later. */
async function check(name, right) {
  let seen;
  const started = Date.now();
  const look = async () => right((seen = await windows()));
  let ok = await until(look, 2500);
  const took = Date.now() - started;
  if (ok) {
    await sleep(500);
    ok = await look();
  }
  console.log(`${ok ? "  ok  " : " FAIL "} ${name}${ok ? "" : ` (${took} ms)`}`);
  if (!ok) await record(name, seen);
  return ok;
}

/** For what was measured: says it, and keeps it when it is not right. */
function note(name, ok, seen) {
  console.log(`${ok ? "  ok  " : " FAIL "} ${name}`);
  if (!ok) failures.push({ name, at: new Date().toISOString(), seen });
}

/** Keeps everything that could explain a failure, some of it from a moment later. */
async function record(name, seen) {
  const page = () =>
    inPage(`(() => {
      const box = (e) => { const r = e?.getBoundingClientRect(); return r && [r.x, r.y, r.width, r.height].map((v) => Math.round(v * devicePixelRatio)); };
      return {
        page: document.querySelector('[aria-current="page"]')?.innerText,
        miniPlayer: box(document.querySelector('[aria-label="Mini player"]')),
        size: [innerWidth, innerHeight, devicePixelRatio], hidden: document.hidden, focused: document.hasFocus(),
        dialog: document.querySelector("[role=dialog]")?.innerText, text: document.body.innerText.slice(0, 600),
      };
    })()`).catch((e) => String(e));
  const first = await page();
  const player = await invoke("player_state").catch((e) => String(e));
  await sleep(2500);
  const later = await windows().catch((e) => String(e));
  const tiles = later.main ? await slots(later).catch((e) => String(e)) : [];
  failures.push({
    name,
    at: new Date().toISOString(),
    windows: seen,
    page: first,
    player,
    later: { windows: later, slots: tiles, page: await page() },
    streams: streams.size,
  });
}

/** The page has loaded and the app answers. */
async function ready() {
  await until(
    () =>
      invoke("settings_get").then(
        () => true,
        () => false,
      ),
    25_000,
  );
}

async function reload() {
  await inPage("void location.reload()");
  await sleep(1500);
  await ready();
}

/** Adds the test channels, for everything about the player. */
async function start() {
  const provider = await invoke("provider_create", { input: { kind: "m3u", name: "Test", config: {}, secret: { url: address } } });
  await invoke("source_refresh", { playlistId: provider.playlists[0].id });
  if (!(await until(async () => (await invoke("library_channels", { query: { limit: 10 } })).items.length === LISTED.length, 15_000)))
    throw new Error("the test channels were not imported");
  await inPage("void location.reload()");
  await sleep(2500);
}

async function watch(channel) {
  await click("Live TV");
  await click(channel);
  await click("Watch");
  const playing = await until(async () => (await invoke("player_state")).phase === "playing", 12_000);
  if (!playing) throw new Error(`the channel does not play: ${JSON.stringify(await invoke("player_state"))}`);
}

/** Sizes as the app counts them: the display may be scaled. */
async function resize(w, h) {
  const scale = await inPage("devicePixelRatio");
  await ask(`place 60 60 ${Math.round(w * scale)} ${Math.round(h * scale)}`);
}

/**
 * How the controls show in a page of theirs that has just opened, as on the
 * first play of a session: whether they appeared, and whether they faded
 * again within the next second and a half (they stay for longer than that).
 */
async function firstShown() {
  // Watching has to start with the page: the blink was over in a third of a second.
  const watcher = `window.seen = { appeared: false, faded: false, resized: 0 };
    let width = 0;
    const look = () => {
      let opacity = 1;
      const dock = document.querySelector(".player-dock");
      for (let e = dock; e; e = e.parentElement) opacity *= getComputedStyle(e).opacity;
      if (dock && opacity > 0.5) {
        if (width && dock.offsetWidth !== width) seen.resized++;
        width = dock.offsetWidth;
        seen.appeared = true;
      }
      if (dock && seen.appeared && opacity < 0.5) seen.faded = true;
      requestAnimationFrame(look);
    };
    look();`;
  const pages = await (await fetch(`http://127.0.0.1:${debugPort}/json`)).json();
  const socket = new WebSocket(pages.find((p) => p.url.includes("overlay")).webSocketDebuggerUrl);
  await new Promise((r, no) => ((socket.onopen = r), (socket.onerror = no)));
  try {
    socket.send(JSON.stringify({ id: 1, method: "Page.enable" }));
    socket.send(JSON.stringify({ id: 2, method: "Page.addScriptToEvaluateOnNewDocument", params: { source: watcher } }));
    socket.send(JSON.stringify({ id: 3, method: "Page.reload" }));
    await sleep(2000);
    return await inPage("window.seen", true);
  } finally {
    socket.close();
  }
}

async function mainPlayer() {
  console.log("\nLive TV");
  await watch("Channel One");
  const scale = await inPage("devicePixelRatio");
  await resize(1200, 760);
  await check("the window takes its test size", (w) => near(w.main.box, [60, 60, 1200 * scale, 760 * scale], 30));
  await check("the controls lie on the picture", together);
  const shown = await firstShown();
  note("the controls appear once, without a blink", shown.appeared && !shown.faded && !shown.resized, JSON.stringify(shown));
  const home = await windows();
  const docked = inside(home);
  const inPlace = (w) => together(w) && near(inside(w), docked);

  await click("Channel Two");
  await until(async () => (await invoke("player_state")).title === "Channel Two");
  await check("another channel plays in the same place", inPlace);

  console.log("\nFull screen, fill and pop-out");
  for (const n of [1, 2, 3]) {
    await press("fullscreen");
    await check(`full screen covers everything (${n})`, (w) => together(w) && near(w.picture.box, w.main.box) && w.main.box[2] > home.main.box[2]);
    await press("fullscreen");
    await check(`and goes back to its place (${n})`, (w) => inPlace(w) && near(w.main.box, home.main.box));
  }
  const offered = await inPage(`!!document.querySelector('[aria-label="Fill window"]')`, true);
  note("a channel in its page can fill the window", offered, offered);
  await press("fill");
  await check("fill covers the window", (w) => together(w) && w.picture.box[2] > w.main.box[2] - 40 && w.picture.box[3] > w.main.box[3] - 40);
  await press("fill");
  await check("and goes back to its place", inPlace);
  await press("pip");
  await check("pop-out has its own window", (w) => w.popOut && near(w.picture.box, w.popOut.box, 12));
  await press("pip");
  await check("and goes back to its place", (w) => !w.popOut && inPlace(w));

  console.log("\nCorner player");
  await click("Home");
  await check("it is in the corner", cornered);
  for (const [w, h] of [
    [1000, 650],
    [1400, 820],
    [920, 620],
    [1200, 760],
  ]) {
    await resize(w, h);
    await check(`and in a window of ${w} × ${h}`, (x) => cornered(x) && near(x.main.box, [60, 60, w * scale, h * scale], 30));
  }
  await ask("max");
  await check("and maximized", (w) => cornered(w) && w.main.box[2] > home.main.box[2] + 100);
  await ask("restore");
  await check("and restored", (w) => cornered(w) && near(w.main.box, home.main.box, 20));
  await press("fullscreen");
  await check("full screen from the corner", (w) => together(w) && near(w.picture.box, w.main.box));
  await press("fullscreen");
  await check("and back to the corner", cornered);
  for (let n = 1; n <= rounds; n++) {
    await click("Live TV");
    if (!(await check(`to Live TV and back, ${n} of ${rounds}`, inPlace))) continue;
    await click(n % 2 ? "Movies" : "Home");
    await check(`   in the corner again`, cornered);
  }

  // The page's updates are handled side by side: an older one still under way
  // must not have the last word (it left the picture behind, rarely, on the
  // way to the corner).
  const old = { x: docked[0], y: docked[1], width: docked[2], height: docked[3] };
  const [tries, end] = [60, Date.now() + 10_000];
  let wrong = 0;
  let done = 0;
  await click("Home");
  await until(async () => cornered(await windows()));
  for (; done < tries && Date.now() < end; done++) {
    await inPage(`(async () => {
      const send = (rect, seq) => window.__TAURI_INTERNALS__.invoke("player_set_bounds", { rect, seq, viewport: [innerWidth * devicePixelRatio, innerHeight * devicePixelRatio] });
      const r = document.querySelector('[aria-label="Mini player"]').getBoundingClientRect();
      const seq = Math.floor((performance.timeOrigin + performance.now()) * 1000);
      const corner = Object.fromEntries(["x", "y", "width", "height"].map((k) => [k, r[k] * devicePixelRatio]));
      await Promise.all([send(${JSON.stringify(old)}, seq), send(corner, seq + 1)]);
    })()`);
    await sleep(40);
    // A busy computer may need a moment; the fault lasted up to 3 s.
    if (!(await until(async () => cornered(await windows()), 300))) wrong++;
  }
  await check(`the newer of two places sent at once wins (${done - wrong} of ${done})`, () => done >= 20 && wrong === 0);

  // The same for the glide on the way there: handled after the place it leads
  // to, it held the picture where it had been, for seconds.
  let stuck = 0;
  for (let n = 0; n < 5; n++) {
    await inPage(`(async () => {
      const send = (rect, seq) => window.__TAURI_INTERNALS__.invoke("player_set_bounds", { rect, seq, viewport: [innerWidth * devicePixelRatio, innerHeight * devicePixelRatio] });
      const r = document.querySelector('[aria-label="Mini player"]').getBoundingClientRect();
      const seq = Math.floor((performance.timeOrigin + performance.now()) * 1000);
      const corner = Object.fromEntries(["x", "y", "width", "height"].map((k) => [k, r[k] * devicePixelRatio]));
      await send(${JSON.stringify(old)}, seq);
      await new Promise((r) => setTimeout(r, 100));
      const now = Math.floor((performance.timeOrigin + performance.now()) * 1000);
      await Promise.all([send(corner, now + 1), window.__TAURI_INTERNALS__.invoke("player_ease", { seq: now })]);
    })()`);
    await sleep(700);
    if (!cornered(await windows())) stuck++;
  }
  await check(`a glide handled late does not hold it back (${5 - stuck} of 5)`, () => stuck === 0);

  console.log("\nSettings and reloading");
  await click("Settings");
  await click("Playback");
  const next = '[role=switch][aria-label="Play next episode automatically"]';
  await until(() => inPage(`!!document.querySelector(${JSON.stringify(next)})`));
  await invoke(
    "player_command",
    { command: { type: "setSubtitleStyle", style: { size: "large", color: "yellow", background: "box", raised: true } } },
    true,
  );
  await inPage(`document.querySelector(${JSON.stringify(next)}).click()`);
  await sleep(200);
  await click("Save");
  let saved;
  await until(async () => (saved = await invoke("settings_get")).autoNextEpisode === false);
  await check("saving a page keeps what the player changed", () => saved.autoNextEpisode === false && saved.subtitleStyle.color === "yellow");
  await inPage("void location.reload()");
  await sleep(1500);
  await check("a reloaded page leaves no picture or controls behind", (w) => !w.picture?.shown && !w.controls?.shown);
}

/** The bars of controls that show, with their place on screen. */
async function bars(w) {
  const found = await inPage(
    `JSON.stringify([...document.querySelectorAll(".player-dock, .player-card")].filter((e) => { for (; e; e = e.parentElement) if (getComputedStyle(e).opacity === "0") return false; return true; }).map((e) => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height].map((v) => v * devicePixelRatio); }))`,
    true,
  ).then(JSON.parse);
  return found.map(([x, y, ...size]) => [w.controls.box[0] + x, w.controls.box[1] + y, ...size]);
}

/** A glass under each bar, and no other. */
const underBars = (w, found) => found.length > 0 && found.length === w.glass.length && found.every((b) => w.glass.some((g) => near(g, b)));

/** The player over the app's page: the window's title bar lies on the picture. */
async function titleBar() {
  console.log("\nThe title bar on the picture");
  await resize(1200, 760);
  await watch("Channel One");
  await click("Home");
  await check("it is in the corner", cornered);
  const show = () => inPage("void window.dispatchEvent(new PointerEvent('pointermove'))", true);
  // Up to its very top (maximized, a window goes a little past the screen's
  // edges); at the sides and the bottom it has a thin border.
  const covers = (w) =>
    together(w) && w.picture.box[1] - Math.max(0, w.main.box[1]) <= 3 && inside(w)[0] < 12 && gaps(w).every((g) => g >= 0 && g < 12);
  /** The bar at the window's top, over the picture and on glass, as are the others. */
  const barred = (count) => async (w) => {
    await show();
    const found = await bars(w);
    const [bar] = [...found].sort((a, b) => a[1] - b[1]);
    return covers(w) && found.length === count && underBars(w, found) && bar[1] - w.picture.box[1] < 30 && bar[2] > w.picture.box[2] * 0.9;
  };
  const button = (label) =>
    inPage(`(() => { const b = document.querySelector('header [aria-label=${JSON.stringify(label)}]'); b?.click(); return !!b; })()`, true).then(
      (ok) => {
        if (!ok) throw new Error(`no button ${label} in the title bar`);
      },
    );
  await press("mini");
  await check("the picture reaches the window's top, with the bar on it as glass", barred(3));
  const apart = await inPage(
    `(() => { const [a, b] = [...document.querySelectorAll("header, .player-dock")].filter((e, i, all) => all.indexOf(e) === i).map((e) => e.getBoundingClientRect()); return b.top - a.bottom; })()`,
    true,
  );
  note("the tools are below it", apart > 0, apart);
  await inPage(`void document.querySelector('[aria-label="Player settings"]').click()`, true);
  await check("a menu has its own glass too", barred(4));
  await inPage(`void document.querySelector('[aria-label="Player settings"]').click()`, true);
  const was = (await windows()).main.box;
  await button("Maximize");
  await check("its button maximizes the window", async (w) => w.main.box[2] > was[2] + 100 && (await barred(3)(w)));
  await button("Restore");
  await check("and restores it", async (w) => near(w.main.box, was, 20) && (await barred(3)(w)));
  await resize(920, 620);
  await check("it fits a small window", barred(3));
  await resize(1200, 760);
  await press("fill");
  await check("filling the window has no title bar", async (w) => {
    await show();
    return covers(w) && (await bars(w)).length === 2 && !(await inPage(`!!document.querySelector("header")`, true));
  });
  await press("fill");
  await check("and it is back after", barred(3));
  await inPage("void document.documentElement.dispatchEvent(new PointerEvent('pointerleave'))", true);
  await check("it hides with the other controls", (w) => covers(w) && w.glass.length === 0);
  await show();
  await button("Back (Esc)");
  await check("its arrow leads back to the corner", cornered);
}

async function glass() {
  console.log("\nThe glass under the controls");
  // The controls faded out, then a channel that keeps opening: nothing to blur
  // yet, so no glass, which could still show the channel before. Then back to
  // one that plays: glass again, the size of its bars.
  await resize(1200, 760);
  await watch("Channel One");
  const on = (title, phase) =>
    until(async () => {
      const s = await invoke("player_state");
      return s.title === title && s.phase === phase;
    }, 8000);
  let left = 0;
  let misplaced = 0;
  const switches = 10;
  for (let i = 0; i < switches; i++) {
    await inPage("void document.documentElement.dispatchEvent(new PointerEvent('pointerleave'))", true);
    if (!(await until(async () => !(await windows()).glass.length, 8000))) throw new Error("the controls did not hide");
    await press("next");
    if (!(await on("Channel Silent", "opening"))) throw new Error("the silent channel did not open");
    await sleep(300);
    if ((await windows()).glass.length) left++;
    await press("previous");
    if (!(await on("Channel One", "playing"))) throw new Error("the first channel did not come back");
    await inPage("void window.dispatchEvent(new PointerEvent('pointermove'))", true);
    await sleep(400);
    const w = await windows();
    if (!underBars(w, await bars(w))) misplaced++;
  }
  await check(`no glass is left while a channel opens (${switches - left} of ${switches})`, () => left === 0);
  await check(`the glass is exactly under its bars once it plays (${switches - misplaced} of ${switches})`, () => misplaced === 0);
}

/**
 * Multi-view's slots as the page has them, with their place on screen. The
 * window has a thin border at the sides and the bottom, around the page.
 */
async function slots(w) {
  const { found, size } = await inPage(`(() => {
    const px = (v) => v * devicePixelRatio;
    const found = [...document.querySelectorAll(".grid > .on-picture")].map((e) => {
      const r = e.firstElementChild.getBoundingClientRect();
      return { box: [r.x, r.y, r.width, r.height].map(px), title: e.querySelector("span.truncate")?.innerText, live: e.innerText.includes("Live") };
    });
    return { found, size: [px(innerWidth), px(innerHeight)] };
  })()`);
  const [x, y, width, height] = w.main.box;
  const side = (width - size[0]) / 2;
  const top = Math.max(0, height - size[1] - side);
  return found.map((s) => ({ ...s, box: [x + side + s.box[0], y + top + s.box[1], s.box[2], s.box[3]] }));
}

async function multiView() {
  console.log("\nMulti-view");
  await resize(1200, 760);
  // It takes over from the main player.
  await watch("Channel One");
  await click("Multi-view");

  /** Which picture window each channel has, learnt when it is added. */
  const windowOf = new Map();
  const add = async (channel, button = "Add channel") => {
    const before = new Set((await windows()).pictures.map((p) => p.id));
    await click(button);
    const typed = await until(() =>
      inPage(`(() => {
        const field = document.querySelector('[role=dialog] input');
        if (!field) return false;
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(field, ${JSON.stringify(channel)});
        field.dispatchEvent(new Event("input", { bubbles: true }));
        return true;
      })()`),
    );
    if (!typed) throw new Error("the channel picker did not open");
    await click(channel);
    let added;
    await until(async () => (added = (await windows()).pictures.filter((p) => !before.has(p.id) && !windowOf.has(p.id))).length === 1, 8000);
    const live = await until(async () => (await slots(await windows())).some((s) => s.title === channel && s.live), 8000);
    if (!live) throw new Error(`${channel} does not play in multi-view`);
    if (added.length === 1) windowOf.set(channel, added[0].id);
  };
  /** Exactly these channels show, each in its own slot, and nothing else. */
  const shows =
    (...channels) =>
    async (w) => {
      const filled = (await slots(w)).filter((s) => s.title);
      return (
        !w.controls?.shown &&
        w.pictures.length === channels.length &&
        filled.length === channels.length &&
        channels.every((c) => {
          const slot = filled.find((s) => s.title === c);
          return near(w.pictures.find((p) => p.id === windowOf.get(c))?.box, slot?.box);
        })
      );
    };
  const layout = (label) => click(label);
  const [one, two, three, four] = CHANNELS.map((c) => `Channel ${c}`);

  await add(one);
  await check("the first channel replaces the main player", shows(one));
  await add(two);
  await add(three);
  await add(four);
  const all = shows(one, two, three, four);
  await check("four channels, each in its own slot", all);
  await check("one connection each", () => streams.size === 4);
  for (const [w, h] of [
    [1000, 650],
    [1400, 820],
    [1200, 760],
  ]) {
    await resize(w, h);
    await check(`and in a window of ${w} × ${h}`, all);
  }
  await ask("max");
  await check("and maximized", all);
  await ask("restore");
  await check("and restored", all);
  await click("Collapse");
  await check("and with the menu collapsed", all);
  await click("Expand");
  await check("and expanded", all);

  await click("Change channel");
  await check("the channel picker is not covered by a picture", async (w) => {
    const dialog = await inPage(`(() => { const r = document.querySelector("[role=dialog]")?.getBoundingClientRect(); return r && r.width > 0; })()`);
    return dialog && w.pictures.length === 0;
  });
  // Not by name alone: the window has a "Close" of its own.
  await inPage(`document.querySelector('[role=dialog] [aria-label="Close"]').click()`);
  await check("and they come back after it", all);

  // Two updates at once, as for the corner player: the newer must win.
  let wrong = 0;
  let done = 0;
  for (const end = Date.now() + 8000; done < 40 && Date.now() < end; done++) {
    await inPage(`(async () => {
      const send = (rects, seq) => window.__TAURI_INTERNALS__.invoke("multiview_bounds", { rects, seq });
      const now = [...document.querySelectorAll(".grid > .on-picture")].map((e, slot) => {
        const r = e.firstElementChild.getBoundingClientRect();
        return { slot, rect: Object.fromEntries(["x", "y", "width", "height"].map((k) => [k, r[k] * devicePixelRatio])) };
      });
      const old = now.map((t) => ({ ...t, rect: { ...t.rect, x: t.rect.x / 2, width: t.rect.width / 2 } }));
      const seq = Math.floor((performance.timeOrigin + performance.now()) * 1000);
      await Promise.all([send(old, seq), send(now, seq + 1)]);
    })()`);
    await sleep(40);
    // As there, with a moment for a busy computer.
    if (!(await until(async () => all(await windows()), 300))) wrong++;
  }
  await check(`the newer of two places sent at once wins (${done - wrong} of ${done})`, () => done >= 15 && wrong === 0);

  await layout("One large");
  await check("three: the fourth is closed", shows(one, two, three));
  await layout("Two side");
  await check("two side by side", shows(one, two));
  await check("and the others' connections are free", () => streams.size === 2);
  await layout("Four in");
  await check("back to four slots", shows(one, two));
  await click("Remove channel");
  await check("removing a channel leaves the other", shows(two));
  await add(three);
  await check("its slot takes another", shows(two, three));

  await click("Home");
  await check("leaving closes every picture", (w) => w.pictures.length === 0);
  await check("and frees every connection", () => streams.size === 0);

  await click("Multi-view");
  await add(one);
  await add(two);
  await inPage("void location.reload()");
  await sleep(2500);
  // Either is right: they are closed, or the page took them up again.
  await check("a reloaded page takes them up again in their slots, or closes them", async (w) =>
    w.pictures.length === 0 ? streams.size === 0 : await shows(one, two)(w),
  );
}

let problem;
try {
  await ready();
  const kit = { base: address.replace("/list.m3u", ""), inPage, invoke, click, until, check, watch, press, reload, sleep, note, data };
  if (!only || only === "first") await firstRun(kit);
  if (!only || only === "home") await home(kit);
  if (!only || only === "titles") {
    await movies(kit);
    await series(kit);
    await favoritesAndHistory(kit);
  }
  if (!only || only === "large") await largeLibrary(kit);
  if (!["first", "home", "titles", "large"].includes(only)) await start();
  if (!only || only === "player") await mainPlayer();
  if (!only || only === "glass") {
    await glass();
    await titleBar();
  }
  if (!only || only === "multi") await multiView();
} catch (e) {
  problem = e;
  if (!(e instanceof Interrupted)) await record("stopped", await windows().catch(String)).catch(() => {});
}
if (failures.length) {
  const logs = existsSync(join(data, "logs"))
    ? readdirSync(join(data, "logs"))
        .map((f) => readFileSync(join(data, "logs", f), "utf8"))
        .join("\n")
    : "";
  mkdirSync(join(here, "results"), { recursive: true });
  const file = join(here, "results", `${new Date().toISOString().replace(/[:.]/g, "-")}.json`);
  writeFileSync(file, JSON.stringify({ problem: problem && String(problem.stack), failures, log: logs.split("\n").slice(-200) }, null, 2));
  console.log(`\nWhat the app looked like: ${file}`);
}
const closed = new Promise((r) => app.once("exit", r));
app.kill();
helper.kill();
source.close();
source.closeAllConnections();
await Promise.race([closed, sleep(3000)]);
// Its browser processes let go of their files a moment later.
for (let i = 0; i < 10; i++) {
  try {
    rmSync(data, { recursive: true, force: true });
    break;
  } catch {
    await sleep(500);
  }
}
if (problem instanceof Interrupted) console.log(`\nStopped, nothing proved: ${problem.message}. Leave the test window alone and run it again.`);
else if (problem) console.log(`\nStopped: ${problem.message}`);
else console.log(failures.length ? `\n${failures.length} FAILED` : "\nAll passed");
process.exit(problem || failures.length ? 1 : 0);
