// A very large library in the running app: how long each screen takes to show
// what was asked for, counted in the page itself, from the click to the picture.
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

import { large } from "./provider.mjs";

const PAGE = "#root [data-under-player]";
/** Longest a screen may take, in ms: more is felt as waiting. */
const QUICK = 700;

export async function largeLibrary(kit) {
  const { base, inPage, invoke, until, reload, note, data } = kit;
  /** Does `act` in the page and waits for `done` there; how long until it was drawn. */
  const timed = (act, done, limit = 10_000) =>
    inPage(`(async () => {
      const page = () => document.querySelector(${JSON.stringify(PAGE)});
      const cards = (l) => [...document.querySelectorAll('[role=list][aria-label="' + l + '"] [role=listitem]')].map((e) => e.innerText);
      const named = (t) => [...document.querySelectorAll("button, a, [role=menuitem], [role=menuitemradio], [role=option]")].find((b) => [...(b.innerText || "").split("\\n"), b.ariaLabel || ""].some((l) => l.trim() === t));
      const type = (label, text) => {
        const f = document.querySelector('input[aria-label="' + label + '"]');
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(f, text);
        f.dispatchEvent(new Event("input", { bubbles: true }));
      };
      // Titles end in their number, which gives the category.
      const seventh = (l) => cards(l).map((c) => Number(/[a-z] (\\d+)$/m.exec(c)?.[1]) % 120 === 6);
      const scroller = () => { let e = document.querySelector("${PAGE} [role=listitem]"); while (e && !(e.scrollHeight > e.clientHeight + 50 && /auto|scroll/.test(getComputedStyle(e).overflowY))) e = e.parentElement; return e; };
      const frame = () => new Promise((r) => requestAnimationFrame(r));
      const start = performance.now();
      let longest = 0, last = start;
      ${act};
      for (;;) {
        await frame();
        const at = performance.now();
        longest = Math.max(longest, at - last);
        last = at;
        if (${done}) { await frame(); return { ms: Math.round(performance.now() - start), longest: Math.round(longest) }; }
        if (at - start > ${limit}) return { ms: null, longest: Math.round(longest), text: page()?.innerText.slice(0, 300) };
      }
    })()`);
  const quick = async (name, act, done) => {
    const t = await timed(act, done);
    note(`${name}: ${t.ms ?? "never"} ms, longest pause ${t.longest} ms`, t.ms !== null && t.ms <= QUICK, t);
  };

  console.log(`\nA large library: ${large.channels} channels, ${large.movies} films, ${large.series} series`);
  /** Adds the account; the source's id and how long it took. */
  const add = async (name) => {
    const input = { kind: "xtream", name, config: { server: base, username: "large" }, secret: { password: "right" } };
    const began = Date.now();
    const { id } = await invoke("provider_create", { input });
    let slowest = 0;
    const status = async () => {
      const t = Date.now();
      const s = (await invoke("providers_list")).find((p) => p.id === id)?.playlists[0]?.syncStatus;
      slowest = Math.max(slowest, Date.now() - t);
      return s;
    };
    await until(async () => ["ok", "error"].includes(await status()), 90_000);
    const took = Date.now() - began;
    return { id, took, slowest, ok: (await status()) === "ok", says: `${(took / 1000).toFixed(1)} s, the app answering within ${slowest} ms` };
  };
  const first = await add("Large account");
  note(`imported in ${first.says}`, first.ok && first.slowest < 1000);
  // What a refresh does too: it once took four times as long.
  const again = await add("Large account, again");
  note(`the same titles once more in ${again.says}`, again.ok && again.slowest < 1000 && again.took < first.took * 2 + 1000);
  await reload();

  for (const [page, one] of [
    ["Movies", "movies"],
    ["Series", "series"],
  ]) {
    await quick(`${page} opens`, `named("${page}").click()`, `cards("${page}").length > 5`);
    await quick(
      `${page} typed filter`,
      `type("Filter ${one}", "harbour 77")`,
      `cards("${page}").length && cards("${page}").every((c) => /harbour/i.test(c) && c.includes("77"))`,
    );
    await quick(`${page} nothing found`, `type("Filter ${one}", "zzzz")`, `page().innerText.includes("No ${one} match")`);
    await quick(`${page} all again`, `type("Filter ${one}", "")`, `cards("${page}").length > 5`);
    await quick(`${page} one category`, `named("Large ${one} 7").click()`, `cards("${page}").length > 5 && seventh("${page}").every(Boolean)`);
    await quick(`${page} every category`, `named("All ${one}").click()`, `cards("${page}").length > 5 && !seventh("${page}").every(Boolean)`);
    await quick(
      `${page} scrolled down 20 screens`,
      `let n = 0; const s = scroller(); const go = () => { s.scrollTop += s.clientHeight; if (++n < 20) requestAnimationFrame(() => requestAnimationFrame(go)); }; go()`,
      `n >= 20 && cards("${page}").length > 5 && [...document.querySelectorAll('[role=list][aria-label="${page}"] [role=listitem]')].some((e) => { const r = e.getBoundingClientRect(); return r.top >= 0 && r.top < innerHeight; })`,
    );
  }
  const ids = (await invoke("library_movies", { query: { limit: 200 } })).items.map((m) => m.movieId);
  for (const id of ids) await invoke("favorite_toggle", { target: { kind: "movie", id } });
  await quick(
    "Live TV opens",
    `named("Live TV").click()`,
    `/Large channel \\d+|Channel/.test(page().innerText) && document.querySelectorAll("${PAGE} [role=row], ${PAGE} [role=option], ${PAGE} [role=listitem]").length > 5`,
  );
  await quick(`Favorites with ${ids.length} films`, `named("Favorites").click()`, `page().querySelectorAll("[role=listitem]").length > 5`);
  // Years of watching, written straight into the test copy's own library.
  const library = new DatabaseSync(join(data, "tunr.db"), { timeout: 5000 });
  library.exec(`INSERT INTO playback_history (movie_id, started_at, ended_at, position_ms)
    SELECT id, 1700000000 + id * 60, 1700000000 + id * 60 + 50, 50000 FROM movies ORDER BY id LIMIT 5000`);
  library.close();
  await quick(
    "History with 5000 films",
    `named("History").click()`,
    `page().innerText.includes("What you played") && page().querySelectorAll("li").length > 5`,
  );
  await quick("Home opens", `named("Home").click()`, `page().innerText.length > 100`);
  const asked = async (command, params) => {
    const t = Date.now();
    await invoke(command, params);
    return Date.now() - t;
  };
  for (const [name, command, params] of [
    ["search everywhere", "library_search", { text: "harbour 77", limit: 20 }],
    ["search with one letter", "library_search", { text: "a", limit: 20 }],
  ])
    note(`${name}: ${await asked(command, params)} ms`, true);

  const removing = Date.now();
  for (const { id } of [first, again]) await invoke("provider_remove", { id });
  note(`removed in ${((Date.now() - removing) / 1000).toFixed(1)} s`, Date.now() - removing < 20_000);
  // Its content is deleted in the background: the parts after this one start on a quiet app.
  const left = new DatabaseSync(join(data, "tunr.db"), { readOnly: true, timeout: 5000 });
  const cleaned = await until(() => left.prepare("SELECT count(*) AS n FROM providers WHERE removing = 1").get().n === 0, 90_000);
  left.close();
  note(`and deleted within ${Math.round((Date.now() - removing) / 1000)} s`, cleaned);
  await reload();
}
