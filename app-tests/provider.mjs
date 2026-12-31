// A made-up IPTV provider for the tests: Xtream accounts "north" and "south"
// (password "right"), with a library each, and addresses that go wrong in the
// ways real ones do. Everything is served from this computer.

const day = 86_400;
const now = Math.floor(Date.now() / 1000);

/** The library of an account: every name starts with the account's own. */
export const LIBRARIES = {
  north: { channels: ["North News", "North Sport"], movies: ["North Harbour", "North Lantern", "North Orchard"], series: ["North Station"] },
  south: { channels: ["South Music"], movies: ["South Meadow"], series: ["South Island", "South River"] },
};

/**
 * The account "west": versions and languages, and a series with episodes.
 * After `west.renumbered` is set it lists the same titles under other ids and
 * no longer has one of them, as providers do between two refreshes.
 */
export const west = { renumbered: false };
const WEST_MOVIES = [
  ["EN - West Voyage (2019) 4K", "21"],
  ["EN - West Voyage (2019) HD", "21"],
  ["FR - West Voyage (2019) FHD", "21"],
  ["EN - West Garden (2015)", "22"],
  ["EN - West Winter (2008)", "22"],
];
/** Season and number of the episodes; the last of season 1 is over in seconds. */
const WEST_EPISODES = [
  [1, 1],
  [1, 2],
  [2, 1],
];
const SHORT_EPISODE = 2;
const WEST_SERIES = [
  { id: 1, lang: "EN", title: "Part" },
  { id: 2, lang: "FR", title: "Partie" },
];
const shift = () => (west.renumbered ? 5000 : 0);

function westList(action, url) {
  switch (action) {
    case "get_vod_categories":
      return [
        { category_id: "21", category_name: "West adventures" },
        { category_id: "22", category_name: "West classics" },
      ];
    case "get_series_categories":
      return [{ category_id: "3", category_name: "West series" }];
    case "get_live_categories":
      return [{ category_id: "1", category_name: "West channels" }];
    case "get_live_streams":
      return [{ num: 1, name: "West News", stream_id: 1 + shift(), stream_type: "live", category_id: "1" }];
    case "get_vod_streams":
      return WEST_MOVIES.filter(([name]) => !west.renumbered || !name.includes("Winter")).map(([name, category_id], i) => ({
        num: i + 1,
        name,
        stream_id: 100 + i + shift(),
        category_id,
        container_extension: "mkv",
        added: String(now - (i + 1) * day),
      }));
    case "get_series":
      return WEST_SERIES.map((s) => ({ num: s.id, name: `${s.lang} - West Station`, series_id: s.id + shift(), category_id: "3" }));
    case "get_series_info": {
      const s = WEST_SERIES.find((s) => String(s.id + shift()) === url.searchParams.get("series_id"));
      const episodes = {};
      for (const [season, number] of s ? WEST_EPISODES : [])
        (episodes[season] ??= []).push({
          id: String(s.id * 1000 + season * 10 + number + shift()),
          episode_num: number,
          title: `${s.title} ${season}.${number}`,
          container_extension: "mkv",
          season,
        });
      return { info: {}, seasons: [], episodes };
    }
    default:
      return [];
  }
}

/** The account "large": as many titles as the biggest providers list. */
export const large = { channels: 40_000, movies: 160_000, series: 50_000 };
const WORDS = "Harbour Lantern Orchard Meadow River Island Station Winter Garden Voyage Silent Golden Hidden Broken Distant Northern".split(" ");
const LARGE_CATEGORIES = 120;
/** The nth title: its number is in it, so none are the same film. */
const titled = (i) => `${WORDS[i % 16]} ${WORDS[(i >> 4) % 16]} ${i}`;

function largeList(action) {
  const many = (n, item) => Array.from({ length: n }, (_, i) => item(i));
  const category = (i) => String((i % LARGE_CATEGORIES) + 1);
  const categories = (kind) => many(LARGE_CATEGORIES, (i) => ({ category_id: String(i + 1), category_name: `Large ${kind} ${i + 1}` }));
  switch (action) {
    case "get_live_categories":
      return categories("channels");
    case "get_vod_categories":
      return categories("movies");
    case "get_series_categories":
      return categories("series");
    case "get_live_streams":
      return many(large.channels, (i) => ({
        num: i + 1,
        name: `Large channel ${titled(i)}`,
        stream_id: i + 1,
        stream_type: "live",
        category_id: category(i),
      }));
    case "get_vod_streams":
      return many(large.movies, (i) => ({
        num: i + 1,
        name: `${["EN", "FR", "ES", "DE"][i % 4]} - ${titled(i)} (${1950 + (i % 75)})`,
        stream_id: i + 1,
        category_id: category(i),
        container_extension: "mkv",
        rating: String((i % 90) / 10),
        added: String(now - i * 60),
      }));
    case "get_series":
      return many(large.series, (i) => ({
        num: i + 1,
        name: titled(i),
        series_id: i + 1,
        category_id: category(i),
        last_modified: String(now - i * 60),
      }));
    default:
      return { info: {}, seasons: [], episodes: {} };
  }
}

/** What was asked to be played, as "movie/101" or "series/1012", ids as first listed. */
export const played = [];
/** Notes the stream asked for; true when it is a short one. */
export function stream(path) {
  const [, kind, id] = /^\/(live|movie|series)\/[^/]+\/[^/]+\/(\d+)\./.exec(path) ?? [];
  if (!kind) return false;
  const first = Number(id) % 5000;
  if (played.at(-1) !== `${kind}/${first}`) played.push(`${kind}/${first}`);
  return kind === "series" && first % 100 === 10 + SHORT_EPISODE;
}

function list(user, action, url) {
  if (user === "west") return westList(action, url);
  if (user === "large") return largeList(action);
  const lib = LIBRARIES[user];
  // Ids are the same in both accounts, as with real providers.
  switch (action) {
    case "get_live_categories":
      return [{ category_id: "1", category_name: `${user} channels` }];
    case "get_vod_categories":
      return [{ category_id: "2", category_name: `${user} movies` }];
    case "get_series_categories":
      return [{ category_id: "3", category_name: `${user} series` }];
    case "get_live_streams":
      return lib.channels.map((name, i) => ({ num: i + 1, name, stream_id: i + 1, stream_type: "live", category_id: "1" }));
    case "get_vod_streams":
      return lib.movies.map((name, i) => ({
        num: i + 1,
        name: `${name} (2021)`,
        stream_id: 100 + i,
        category_id: "2",
        container_extension: "mp4",
        added: String(now - (i + 1) * day),
      }));
    case "get_series":
      return lib.series.map((name, i) => ({ num: i + 1, name, series_id: 200 + i, category_id: "3", last_modified: String(now - (i + 1) * day) }));
    case "get_series_info":
      return { info: {}, seasons: [], episodes: {} };
    default:
      return [];
  }
}

/** Requests that were left without an answer on purpose. */
export const unanswered = new Set();

/** Answers what belongs to the provider; false when the request is not for it. */
export function provider(req, res) {
  const url = new URL(req.url, "http://provider.test");
  const user = url.searchParams.get("username");
  const json = (v) => res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(v));
  const silence = () => {
    unanswered.add(res);
    res.on("close", () => unanswered.delete(res));
  };
  switch (url.pathname) {
    case "/player_api.php": {
      if (user === "silent") return (silence(), true);
      const known = (LIBRARIES[user] || user === "west" || user === "large") && url.searchParams.get("password") === "right";
      if (!known) return (json({ user_info: { auth: 0 } }), true);
      const action = url.searchParams.get("action");
      if (action) return (json(list(user, action, url)), true);
      return (
        json({
          user_info: { auth: 1, status: "Active", exp_date: String(now + 90 * day), max_connections: "2", allowed_output_formats: ["ts"] },
          server_info: { timezone: "UTC" },
        }),
        true
      );
    }
    case "/xmltv.php":
      return (res.writeHead(200).end('<?xml version="1.0"?><tv></tv>'), true);
    case "/page.m3u":
      return (res.writeHead(200, { "content-type": "text/html" }).end("<!doctype html><title>Welcome</title><p>Sign in"), true);
    case "/empty.m3u":
      return (res.writeHead(200).end("#EXTM3U\n"), true);
    case "/gone.m3u":
      return (res.writeHead(404).end("Not found"), true);
    case "/silent.m3u":
      return (silence(), true);
    default:
      return false;
  }
}
