// Builds a signed release of TUNR and the file installed copies check for it.
//
//   npm run release -- 0.2.0 "What changed, for users"
//
// See README.md beside this file. Writes release/<version>/: upload both files.
import { execSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const at = (...p) => join(root, ...p);
const stop = (why) => {
  console.error(`\nNot released: ${why}`);
  process.exit(1);
};

const [version, notes = ""] = process.argv.slice(2);
if (!/^\d+\.\d+\.\d+$/.test(version ?? "")) stop('give the version and what changed: npm run release -- 0.2.0 "What changed"');

const confPath = at("src-tauri", "tauri.conf.json");
const conf = JSON.parse(readFileSync(confPath, "utf8"));
const { pubkey, endpoints } = conf.plugins.updater;
if (!pubkey || !endpoints[0]) stop("tauri.conf.json has no update key or address yet (first-time steps in scripts/release/README.md).");
// The build reads only TAURI_SIGNING_PRIVATE_KEY, which may be the key file's path.
const key = process.env.TAURI_SIGNING_PRIVATE_KEY || process.env.TAURI_SIGNING_PRIVATE_KEY_PATH;
if (!key) stop("set TAURI_SIGNING_PRIVATE_KEY to the path of your private key file.");

const newer = (a, b) => a.split(".").map(Number).reduce((r, n, i) => r || n - Number(b.split(".")[i]), 0) > 0;
if (version !== conf.version && !newer(version, conf.version)) stop(`${version} is older than the current version, ${conf.version}.`);
if (execSync("git status --porcelain -uno", { cwd: root }).toString().trim()) stop("there are changes that are not committed.");

// The version is stated in three places; they must agree.
const swap = (file, pattern, to) => {
  const path = at(...file);
  const text = readFileSync(path, "utf8");
  if (!pattern.test(text)) stop(`no version found in ${file.join("/")}`);
  writeFileSync(path, text.replace(pattern, (_, before, after) => before + to + after));
};
swap(["src-tauri", "tauri.conf.json"], /("version": ")[^"]+(")/, version);
swap(["src-tauri", "Cargo.toml"], /^(version = ")[^"]+(")/m, version);
swap(["package.json"], /("version": ")[^"]+(")/, version);

const extra = at("scripts", "release", "signed.conf.json");
execSync(`npx tauri build --config "${extra}"`, { cwd: root, stdio: "inherit", env: { ...process.env, TAURI_SIGNING_PRIVATE_KEY: key } });

const name = `${conf.productName}_${version}_x64-setup.exe`;
const built = at("src-tauri", "target", "release", "bundle", "nsis", name);
if (!existsSync(built) || !existsSync(`${built}.sig`)) stop("the installer or its signature is missing.");

const out = at("release", version);
mkdirSync(out, { recursive: true });
copyFileSync(built, join(out, name));
writeFileSync(
  join(out, "latest.json"),
  JSON.stringify(
    {
      version,
      notes,
      pub_date: new Date().toISOString(),
      platforms: {
        "windows-x86_64": {
          signature: readFileSync(`${built}.sig`, "utf8"),
          // Beside the file that announces it.
          url: new URL(name, endpoints[0]).href,
        },
      },
    },
    null,
    2,
  ),
);
console.log(`\nReady in release/${version}. Upload ${name} first, then latest.json:\ncustomers are offered the version as soon as latest.json is up.`);
