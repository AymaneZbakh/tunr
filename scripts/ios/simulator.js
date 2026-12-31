// Runs in TUNR's page on the simulated iPhone (see simulator.sh).
(async () => {
  if (window.tunrTest) return;
  window.tunrTest = true;
  const invoke = (c, a = {}) => window.__TAURI_INTERNALS__.invoke(c, a);
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  // Into the app's log, which is all that can be read from outside.
  const say = (view) => invoke("app_rendered", { view: `test: ${view}` }).catch(() => undefined);
  const until = async (what, check, ms = 15000) => {
    for (const end = Date.now() + ms; Date.now() < end; await sleep(200)) {
      const found = await check().catch(() => null);
      if (found) return found;
    }
    throw new Error(`waited too long for ${what}`);
  };
  const click = (text) =>
    until(`“${text}”`, async () => {
      const all = [...document.querySelectorAll("button, a, [role=button], [role=row], [role=option], [role=tab]")];
      const e = all.find((b) => (b.innerText || b.ariaLabel || "").split("\n").some((l) => l.trim().startsWith(text)) || b.ariaLabel === text);
      e?.click();
      return !!e;
    });
  try {
    const list = await until("the app", () => invoke("providers_list"));
    await say(`page ${innerWidth}x${innerHeight} scale ${window.visualViewport?.scale} ratio ${devicePixelRatio}`);
    if (!list.length) {
      const p = await invoke("provider_create", {
        input: { kind: "m3u", name: "Test", config: {}, secret: { url: "http://127.0.0.1:8123/list.m3u" } },
      });
      await invoke("source_refresh", { playlistId: p.playlists[0].id });
      await until("the channels", async () => (await invoke("library_channels", { query: { limit: 10 } })).items.length === 1);
      await say("playlist imported");
      location.reload();
      return;
    }
    await sleep(4000);
    await click("Live TV");
    await click("Channel One");
    await click("Watch");
    const s = await until("the picture", async () => {
      const s = await invoke("player_state");
      return s.phase === "playing" && s.position > 2 ? s : null;
    }, 25000);
    await say(`playing ${s.videoWidth}x${s.videoHeight} decoder ${s.hwdec} at ${s.position}`);
  } catch (e) {
    const s = await invoke("player_state").catch(() => null);
    await say(`failed: ${e.message ?? JSON.stringify(e)}; player ${s?.phase} ${s?.lastError}; page ${document.body.innerText.slice(0, 300)}`);
  }
})();
