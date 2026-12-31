// Tests of Movies, Series, Favorites and History in the running app, with the
// provider's account "west" (provider.mjs): films in several versions, and a
// series in two languages. `kit` is what run.mjs offers.
import { played, west } from "./provider.mjs";
import { tools } from "./library.mjs";

/** The page, and a details page drawn over it. */
const PAGE = "#root [data-under-player]";
const DETAILS = "body > .fixed [data-under-player]";
const MENU = "[role=menu], [role=listbox]";

function hands({ inPage, invoke, until, press, sleep }) {
  /** What `scope` says; the page behind an open details page does not count. */
  const says = (scope) => inPage(`[...document.querySelectorAll(${JSON.stringify(scope)})].at(-1)?.innerText ?? ""`);
  const grid = (label) =>
    inPage(
      `[...document.querySelectorAll('[role=list][aria-label="${label}"] [role=listitem]')].map((e) => e.innerText.split("\\n").map((l) => l.trim()).filter(Boolean))`,
    );
  const names = async (label) => (await grid(label)).map((card) => card.find((l) => /^West /.test(l)));
  /** Does `act` to the last thing in `scope` with a line that is `text` (or starts with it). */
  const on = async (scope, text, act = "e.click()") => {
    const hit = await until(() =>
      inPage(`(() => {
        const root = [...document.querySelectorAll(${JSON.stringify(scope)})].at(-1);
        const all = [...(root?.querySelectorAll("button, [role=menuitem], [role=menuitemradio], [role=option], [role=tab], [role=radio]") ?? [])];
        const says = (b) => [...b.innerText.split("\\n"), b.ariaLabel ?? ""].map((l) => l.trim());
        const e = all.find((b) => says(b).includes(${JSON.stringify(text)})) ?? all.find((b) => says(b).some((l) => l.startsWith(${JSON.stringify(text)})));
        if (e) { ${act} }
        return !!e;
      })()`),
    );
    if (!hit) throw new Error(`nothing called “${text}” in ${scope}: ${(await says(scope)).slice(0, 400)}`);
  };
  const RIGHT = `const r = e.getBoundingClientRect(); e.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.x + 20, clientY: r.y + 20 }))`;
  /** Picks from the menu a right-click on a card opens. */
  const pick = async (card, item) => {
    await on(PAGE, card, RIGHT);
    await on(MENU, item);
  };
  const type = (label, text) =>
    inPage(`(() => {
      const f = document.querySelector('input[aria-label="${label}"]');
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(f, ${JSON.stringify(text)});
      f.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
  const back = () => on("body > .fixed:has([data-under-player])", "Back (Esc)");
  const state = () => invoke("player_state");
  /** The stream asked for last, once it plays. */
  const playing = async (what, ms = 12_000) => {
    await until(async () => played.at(-1) === what && (await state()).phase === "playing" && (await state()).position !== null, ms);
    return played.at(-1) === what && (await state()).phase === "playing";
  };
  const seek = async (seconds) => {
    await invoke("player_command", { command: { type: "seek", seconds } });
    return until(async () => Math.abs((await state()).position - seconds) < 8);
  };
  const stop = async () => {
    await press("close");
    await until(async () => (await state()).idle);
    await sleep(300);
  };
  /** The player has all of the window: there is nothing to fill, only full screen. */
  const whole = async (w) => {
    const [filling, screen] = await inPage(`["Fill window", "Full screen"].map((l) => !!document.querySelector('[aria-label="' + l + '"]'))`, true);
    return !filling && screen && w.picture.box[2] > w.main.box[2] - 40 && w.picture.box[3] > w.main.box[3] - 40;
  };
  return { says, grid, names, on, pick, type, back, state, playing, seek, stop, whole };
}

async function add(kit) {
  const { base, invoke, until, reload } = kit;
  // Favorites and history outlive the sources they came from: none from the parts before.
  await invoke("history_clear");
  for (const target of await invoke("favorites_list")) await invoke("favorite_toggle", { target });
  const input = { kind: "xtream", name: "West account", config: { server: base, username: "west" }, secret: { password: "right" } };
  const id = (await invoke("provider_create", { input })).id;
  const ok = () => until(async () => (await invoke("providers_list")).find((p) => p.id === id)?.playlists[0]?.syncStatus === "ok", 10_000);
  if (!(await ok())) throw new Error("the west account was not imported");
  await reload();
  return id;
}

export async function movies(kit) {
  const { check, click, until, sleep } = kit;
  const { says, names, on, pick, type, back, playing, seek, stop, state, whole } = hands(kit);
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  console.log("\nMovies");
  await add(kit);
  await click("Movies");
  await check("each film once, the newest first", async () => same(await names("Movies"), ["West Voyage", "West Garden", "West Winter"]));
  await click("Sort");
  await on(MENU, "Title");
  await check("sorted by title", async () => same(await names("Movies"), ["West Garden", "West Voyage", "West Winter"]));
  await type("Filter movies", "voy");
  await check("filtered as typed", async () => same(await names("Movies"), ["West Voyage"]));
  await type("Filter movies", "zzz");
  await check("nothing found is said", async () => (await says(PAGE)).includes("No movies match"));
  await type("Filter movies", "");
  await click("West classics");
  await check("one category", async () => same(await names("Movies"), ["West Garden", "West Winter"]));
  await click("All movies");

  await on(PAGE, "West Voyage");
  await check("its page lists every version", async () => {
    const page = await says(DETAILS);
    return page.includes("3 versions") && page.includes("French") && page.includes("English") && page.includes("2019");
  });
  await on(`${DETAILS} [role=radiogroup]`, "French");
  await on(DETAILS, "Play");
  await check("the chosen version plays", () => playing("movie/102"));
  await check("in the whole window, with no button to fill it", whole);
  const twice = () => kit.inPage(`void document.querySelector("#root > div").dispatchEvent(new MouseEvent("dblclick", { bubbles: true }))`, true);
  await twice();
  await check("a double-click goes full screen", (w) => w.main.box[2] === w.picture.box[2] && w.main.box[3] === w.picture.box[3]);
  await twice();
  await check("and back to the window", async (w) => w.main.box[2] !== w.picture.box[2] && (await whole(w)));
  await seek(120);
  await stop();
  await check("its page offers to go on from there", async () => /Resume from 2:0\d/.test(await says(DETAILS)));
  await on(DETAILS, "Resume from");
  await check("and does, in the version that was watched", async () => (await playing("movie/102")) && (await state()).position > 110);
  await stop();
  await on(DETAILS, "Play from beginning");
  await check("or starts over", async () => (await playing("movie/102")) && (await state()).position < 60);
  await seek(100);
  await stop();
  await back();
  await check("Movies offers to continue it", async () => (await says(PAGE)).includes("Continue watching"));
  await on(`${PAGE} [aria-label="Continue watching"]`, "West Voyage");
  await check("in the same version, from there", async () => (await playing("movie/102")) && (await state()).position > 90);
  await seek(294);
  await until(async () => (await state()).eof, 10_000);
  await sleep(500);
  await stop();
  await check("watched to the end, it is no longer offered", async () => !(await says(PAGE)).includes("Continue watching"));

  await pick("West Garden", "Play");
  await check("played from its menu", () => playing("movie/103"));
  await stop();
  await pick("West Garden", "Add to favorites");
  await check("and saved from it", async () => (await kit.invoke("favorites_list")).length === 1);
}

export async function series(kit) {
  const { check, click, until, invoke } = kit;
  const { says, on, back, playing, seek, stop, state, whole } = hands(kit);
  const page = () => says(DETAILS);
  console.log("\nSeries");
  await click("Series");
  await on(PAGE, "West Station");
  await check("both languages are one series", async () => (await page()).includes("2 seasons · 3 episodes"));
  await check("in one language at a time", async () => (await page()).includes("Part 1.1") && !(await page()).includes("Partie"));
  await on(DETAILS, "Language:");
  await on(MENU, "French");
  await check("episode names follow the language", async () => (await page()).includes("Partie 1.1") && !(await page()).includes("Part 1.1"));
  await on(DETAILS, "Play episode 1");
  await check("an episode plays in that language", () => playing("series/2011"));
  await check("an episode has the whole window too", whole);
  await seek(120);
  await stop();
  await check("and goes on from where it stopped", async () => /Resume from 2:0\d/.test(await page()));
  await on(DETAILS, "Resume from");
  await check("in that language", async () => (await playing("series/2011")) && (await state()).position > 110);
  await stop();
  await on(DETAILS, "Play episode 2");
  await check("a short one starts", () => playing("series/2012"));
  await check("the next episode follows, in the same language", () => until(() => playing("series/2021", 100), 15_000));
  await stop();
  await check("and is what the page goes on with", async () => /Play next · S2 · E1|Resume from/.test(await page()));
  await on(DETAILS, "Season 2");
  await check("season 2 has its own list", async () => (await page()).includes("Partie 2.1") && !(await page()).includes("Partie 1.1"));
  await on(DETAILS, "Add to favorites");
  await check("saved", async () => (await page()).includes("In favorites") && (await invoke("favorites_list")).length === 2);
  await back();
}

export async function favoritesAndHistory(kit) {
  const { check, click, until, invoke, inPage, reload } = kit;
  const { answer, remove, welcome } = tools(kit);
  const { says, on, pick, type, playing, stop, state } = hands(kit);
  const main = () => says(PAGE);
  console.log("\nFavorites and History");
  await kit.watch("West News");
  await stop();
  await invoke("favorite_toggle", {
    target: { kind: "movie", id: (await invoke("library_movies", { query: { search: "Winter" } })).items[0].movieId },
  });
  await reload();
  await click("Favorites");
  await check("everything saved is there", () => all(main, ["West Garden", "West Winter", "West Station"]));
  await pick("West Garden", "New folder…");
  await until(() => inPage(`!!document.querySelector('input[aria-label="Folder name"]')`));
  await type("Folder name", "Weekend");
  await answer("Create");
  await on(`${PAGE} [aria-label="Folders"]`, "Weekend");
  await check("a folder holds what was filed in it", async () => (await main()).includes("West Garden") && !(await main()).includes("West Station"));
  await on(`${PAGE} [aria-label="Folders"]`, "All favorites");
  await pick("West Winter", "Remove from favorites");
  await check("removed, it is gone at once", async () => !(await main()).includes("West Winter") && (await main()).includes("West Garden"));
  await invoke("favorite_toggle", {
    target: { kind: "movie", id: (await invoke("library_movies", { query: { search: "Winter" } })).items[0].movieId },
  });

  await click("History");
  await check("what was played, newest first", async () => {
    const rows = await inPage(`[...document.querySelectorAll("#root [data-under-player] li")].map((l) => l.innerText)`);
    const want = ["West News", "S2 · E1", "S1 · E2", "S1 · E1", "West Garden", "West Voyage"];
    return rows.length === want.length && want.every((w, i) => rows[i].includes(w));
  });
  await on(`${PAGE} li:nth-child(4)`, "Resume West Station");
  await check("an episode goes on in the language it was watched in", async () => (await playing("series/2011")) && (await state()).position > 110);
  await stop();
  // The provider renumbers everything and drops a film.
  west.renumbered = true;
  const playlistId = (await invoke("providers_list"))[0].playlists[0].id;
  const before = (await invoke("providers_list"))[0].playlists[0].lastSyncAt;
  await until(() => Date.now() / 1000 > before + 1.2);
  await invoke("source_refresh", { playlistId });
  await until(async () => (await invoke("providers_list"))[0].playlists[0].lastSyncAt > before, 10_000);
  await reload();
  await click("Favorites");
  await check("after a refresh with other ids, favorites are kept", () => all(main, ["West Garden", "West Station"]));
  await on(`${PAGE} [aria-label="Folders"]`, "Weekend");
  await check("and so are folders", async () => (await main()).includes("West Garden"));
  await click("History");
  await check("and history", () => all(main, ["West News", "West Station", "West Garden", "West Voyage"]));
  await on(PAGE, "Clear");
  await answer("Clear history");
  await check("cleared, it is empty", async () => (await main()).includes("Nothing watched yet"));
  west.renumbered = false;
  await remove("West account");
  await check("all removed: the welcome page", () => welcome(100));
}

const all = async (page, titles) => {
  const text = await page();
  return titles.every((t) => text.includes(t));
};
