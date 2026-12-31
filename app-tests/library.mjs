// Tests of the running app without a source, with one, and with several: the
// first screen, what it says when a playlist does not work, and Home. The
// provider is made up (provider.mjs). `kit` is what run.mjs offers.
import { LIBRARIES, unanswered } from "./provider.mjs";

const every = (user) => Object.values(LIBRARIES[user]).flat();

export function tools({ inPage, invoke, click, until }) {
  const text = () => inPage("document.body.innerText");
  const shows = (words, ms = 5000) => until(async () => (await text()).includes(words), ms);
  const welcome = (ms) => shows("Connect your playlist", ms);
  /** Types into the field with this label. */
  const fill = async (label, value) => {
    const found = await until(() =>
      inPage(`(() => {
        const field = [...document.querySelectorAll("label")].find((l) => l.querySelector("span")?.innerText === ${JSON.stringify(label)})?.querySelector("input");
        if (!field) return false;
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(field, ${JSON.stringify(value)});
        field.dispatchEvent(new Event("input", { bubbles: true }));
        return true;
      })()`),
    );
    if (!found) throw new Error(`no field called “${label}”`);
  };
  /** Clicks a button of the open dialog (the window has a Close of its own). */
  const answer = async (button) => {
    const clicked = await until(() =>
      inPage(`(() => {
        const b = [...document.querySelectorAll("[role=dialog] button")].find((b) => b.innerText.trim() === ${JSON.stringify(button)});
        b?.click();
        return !!b;
      })()`),
    );
    if (!clicked) throw new Error(`the open dialog has no “${button}”`);
  };
  const dialog = () => inPage(`document.querySelector("[role=dialog]")?.innerText ?? ""`);
  const login = async (server, user, password) => {
    await click("Xtream Codes");
    await fill("Server", server);
    await fill("User name", user);
    await fill("Password", password);
  };
  /** Removes a source the way people do, from Settings. */
  const remove = async (name) => {
    await click("Settings");
    await click("Sources");
    const asked = await until(() =>
      inPage(`(() => {
        const b = [...document.querySelectorAll("li")].find((l) => l.innerText.includes(${JSON.stringify(name)}))?.querySelector('[aria-label="Remove"]');
        b?.click();
        return !!b;
      })()`),
    );
    if (!asked) throw new Error(`no source called “${name}” to remove`);
    await answer("Remove source");
  };
  const sources = async () => (await invoke("providers_list")).map((p) => p.name);
  return { text, shows, welcome, fill, answer, dialog, login, remove, sources };
}

/** TUNR as a new customer meets it: nothing connected yet. */
export async function firstRun(kit) {
  const { base, check, click, invoke, until } = kit;
  const { text, shows, welcome, fill, answer, dialog, login, remove, sources } = tools(kit);
  console.log("\nThe first run");
  await check("it opens on the welcome page", () => welcome());

  await login(base, "north", "wrong");
  await click("Test connection");
  await check("a wrong password is named when it is tested", () => shows("server rejected the user name or password"));
  await login(base, "north", "right");
  await click("Test connection");
  await check("the right one is accepted", () => shows("Account active"));

  const broken = [
    ["a web page", `${base}/page.m3u`, "web page instead of a playlist"],
    ["an empty playlist", `${base}/empty.m3u`, "no channels, movies or series"],
    ["an address with nothing there", `${base}/gone.m3u`, "nothing was found at this address"],
    ["a server that is not there", "http://127.0.0.1:9/list.m3u", "could not connect to the server"],
  ];
  for (const [name, address, reason] of broken) {
    await click("M3U playlist");
    await fill("Name", "Broken");
    await fill("Playlist address", address);
    await click("Add playlist");
    await until(async () => (await dialog()).includes("Failed"), 15_000);
    await check(`${name}: it says what is wrong`, async () => {
      const said = (await dialog()).toLowerCase();
      return said.includes("failed") && said.includes(reason) && !said.includes("waiting for") && !said.includes("provider error");
    });
    await answer("Close");
    await remove("Broken");
    if (!(await welcome())) throw new Error("the welcome page did not come back");
  }

  await login(base, "silent", "x");
  await fill("Name", "Silent");
  await click("Add playlist");
  await until(() => unanswered.size > 0);
  await answer("Cancel import");
  await check("a server that never answers can be given up on", async () => (await dialog()).includes("Cancelled") && unanswered.size === 0);
  await answer("Close");
  await remove("Silent");
  if (!(await welcome())) throw new Error("the welcome page did not come back");

  await login(base, "north", "mistyped");
  await fill("Name", "North TV");
  await click("Add playlist");
  await until(async () => (await dialog()).includes("Failed"));
  await answer("Edit details");
  await check("a mistyped password: the failed import opens the details", async () => {
    const said = await dialog();
    return said.includes("Edit North TV") && said.includes("Save and refresh");
  });
  await answer("Cancel");
  await check("Home says it could not be loaded, and why", async () => {
    const page = await text();
    return page.includes("North TV could not be loaded") && page.includes("server rejected the user name or password") && !page.includes("to start.");
  });
  await click("Edit details");
  await fill("Password", "right");
  await answer("Save and refresh");
  await check("corrected there, it shows its library", async () => {
    const page = await text();
    return LIBRARIES.north.movies.every((m) => page.includes(m)) && page.includes("2 channels") && !page.includes("could not be loaded");
  });
  await until(async () => !(await dialog()));
  await kit.watch(LIBRARIES.north.channels[0]);
  await check("and its first channel plays", async () => (await invoke("player_state")).phase === "playing");
  await kit.press("close");
  await remove("North TV");
  await check("removing it brings the welcome page back", async () => (await welcome(100)) && (await sources()).length === 0);
}

/** Home with one source, with two, and after a source is gone. */
export async function home(kit) {
  const { base, check, click, invoke, until } = kit;
  const { text, shows, welcome, remove } = tools(kit);
  console.log("\nHome");
  const add = async (user) => {
    const input = { kind: "xtream", name: `${user} account`, config: { server: base, username: user }, secret: { password: "right" } };
    const id = (await invoke("provider_create", { input })).id;
    const done = await until(async () => (await invoke("providers_list")).find((p) => p.id === id)?.playlists[0]?.syncStatus === "ok", 10_000);
    if (!done) throw new Error(`the ${user} account was not imported`);
    return id;
  };
  const lists = (user) => async () => {
    const page = await text();
    const lib = LIBRARIES[user];
    return [...lib.movies, ...lib.series].every((t) => page.includes(t));
  };
  const nothingOf = (user) => async () => {
    const page = (await text()).toLowerCase();
    return !page.includes(`${user} account`) && every(user).every((t) => !page.includes(t.toLowerCase()));
  };

  const north = await add("north");
  await invoke("provider_set_default", { id: north });
  await kit.reload();
  await click("Home");
  await check("one source: its movies and series", lists("north"));

  await kit.watch(LIBRARIES.north.channels[0]);
  await kit.press("close");
  const { items } = await invoke("library_movies", { query: { limit: 10 } });
  await invoke("favorite_toggle", { target: { kind: "movie", id: items[0].movieId } });
  await kit.reload();
  await click("Home");
  await check("what was watched and saved is there", async () => (await shows("recently watched")) && (await shows("Movies and series you saved")));

  await add("south");
  await kit.reload();
  await click("Home");
  await check("a second source does not mix into the first", async () => (await lists("north")()) && (await nothingOf("south")()));

  await remove("north account");
  await click("Home");
  await check("the first removed: the second takes over", lists("south"));
  await check("and nothing of the first is left", nothingOf("north"));
  await kit.reload();
  await click("Home");
  await check("nor after a restart of the page", async () => (await lists("south")()) && (await nothingOf("north")()));

  await remove("south account");
  await check("the last removed: the welcome page", () => welcome(100));
}
