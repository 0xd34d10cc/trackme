import { randomUUID } from "node:crypto";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { gunzipSync, gzipSync } from "node:zlib";

const endpoint = "https://discord.com/api/v10/games/detectable";
const snapshot = fileURLToPath(new URL("../src-tauri/discord-games.json.gz", import.meta.url));
const version = 1;

function normalizeRule(value) {
  if (typeof value !== "string") return null;
  const rule = value.replaceAll("\\", "/").toLowerCase();
  // Only literal relative Windows paths. Discord also publishes special rules
  // such as >javaw.exe, which need information beyond the executable path.
  if (!rule.endsWith(".exe") || /[<>:"|?*\x00-\x1f]/.test(rule)) return null;
  if (rule.split("/").some((part) => !part || part === "." || part === "..")) return null;
  return rule;
}

export function makeCatalog(payload) {
  if (!Array.isArray(payload)) throw new Error("Discord returned an unexpected catalog format");
  const games = new Map();
  for (const game of payload) {
    if (typeof game?.id !== "string" || !/^\d+$/.test(game.id) ||
        typeof game.name !== "string" || !game.name.trim() || !Array.isArray(game.executables)) {
      continue;
    }
    for (const exe of game.executables) {
      if (exe?.os !== "win32" || exe.is_launcher !== false ||
          (exe.arguments != null && exe.arguments !== "")) continue;
      const rule = normalizeRule(exe.name);
      if (!rule) continue;
      const name = game.name.trim();
      const entry = games.get(game.id) ?? { id: game.id, name, rules: new Set() };
      if (name < entry.name) entry.name = name;
      entry.rules.add(rule);
      games.set(game.id, entry);
    }
  }
  return validateCatalog({
    version,
    games: [...games.keys()].sort().map((id) => {
      const game = games.get(id);
      return { ...game, rules: [...game.rules].sort() };
    }),
  });
}

function validateCatalog(catalog) {
  const ids = new Set();
  if (catalog?.version !== version || !Array.isArray(catalog.games) || !catalog.games.length) {
    throw new Error("The catalog contains no usable Windows games or has an unsupported format");
  }
  for (const game of catalog.games) {
    if (typeof game?.id !== "string" || !/^\d+$/.test(game.id) || ids.has(game.id) ||
        typeof game.name !== "string" || !game.name.trim() ||
        !Array.isArray(game.rules) || !game.rules.length ||
        new Set(game.rules).size !== game.rules.length ||
        game.rules.some((rule) => typeof rule !== "string" || normalizeRule(rule) !== rule)) {
      throw new Error("The catalog contains an invalid game entry");
    }
    ids.add(game.id);
  }
  return catalog;
}

export async function refreshGames({ output = snapshot, fetchCatalog = fetch, log = console } = {}) {
  let catalog;
  try {
    const response = await fetchCatalog(endpoint, { signal: AbortSignal.timeout(15_000) });
    if (!response.ok) throw new Error(`Discord returned HTTP ${response.status}`);
    catalog = makeCatalog(await response.json());
  } catch (error) {
    let cached;
    try {
      cached = validateCatalog(JSON.parse(gunzipSync(await readFile(output)).toString("utf8")));
    } catch (cacheError) {
      throw new Error(`Could not refresh Discord's game catalog (${error.message}). No valid cached ` +
        `snapshot is available (${cacheError.message}). Run npm run games:refresh with access to discord.com.`);
    }
    log.warn(`Discord catalog refresh failed (${error.message}). Using the cached snapshot with ${cached.games.length} games.`);
    return;
  }

  const bytes = gzipSync(JSON.stringify(catalog), { level: 9 });
  const temporary = `${output}.${randomUUID()}.tmp`;
  await mkdir(dirname(output), { recursive: true });
  try {
    await writeFile(temporary, bytes, { flag: "wx" });
    await rename(temporary, output);
  } finally {
    await rm(temporary, { force: true });
  }
  log.info(`Embedded Discord catalog prepared with ${catalog.games.length} games (${bytes.length} bytes gzipped).`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    await refreshGames();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
