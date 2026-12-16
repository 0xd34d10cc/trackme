import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { gunzipSync } from "node:zlib";
import { makeCatalog, refreshGames } from "./refresh-games.mjs";

const rule = (name, overrides) => ({ name, os: "win32", is_launcher: false, ...overrides });
const payload = [
  { id: "20", name: "Beta", executables: [rule("beta.exe")] },
  {
    id: "10",
    name: "Alpha",
    executables: [
      rule("Alpha\\BIN\\PLAY.EXE"),
      rule("alpha/bin/play.exe"),
      rule("play.exe"),
      rule("launcher.exe", { is_launcher: true }),
      rule("lin.exe", { os: "linux" }),
      rule("javaw.exe", { arguments: "Alpha.Main" }),
      rule(">javaw.exe"),
      rule("alpha/*/play.exe"),
      rule("../play.exe"),
    ],
  },
  { id: "30", name: "No playable executable", executables: [rule("launch.exe", { is_launcher: true })] },
];

test("converts the catalog to sorted literal Windows executable rules", () => {
  const expected = {
    version: 1,
    games: [
      { id: "10", name: "Alpha", rules: ["alpha/bin/play.exe", "play.exe"] },
      { id: "20", name: "Beta", rules: ["beta.exe"] },
    ],
  };
  assert.deepEqual(makeCatalog(payload), expected);
  assert.deepEqual(makeCatalog([...payload].reverse()), expected);
});

test("refresh writes gzip, keeps the last valid snapshot and fails without one", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "trackme-games-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const output = join(directory, "discord-games.json.gz");
  const warnings = [];
  const log = { info() {}, warn: (message) => warnings.push(message) };
  const unavailable = () => Promise.resolve(new Response(null, { status: 503 }));

  await assert.rejects(refreshGames({ output, fetchCatalog: unavailable, log }), /No valid cached snapshot/);
  await refreshGames({ output, fetchCatalog: () => Promise.resolve(Response.json(payload)), log });
  const snapshot = await readFile(output);
  assert.deepEqual(JSON.parse(gunzipSync(snapshot).toString("utf8")), makeCatalog(payload));

  await refreshGames({ output, fetchCatalog: () => Promise.resolve(Response.json({})), log });
  assert.match(warnings[0], /Using the cached snapshot with 2 games/);
  assert.deepEqual(await readFile(output), snapshot);

  await writeFile(output, "invalid gzip");
  await assert.rejects(refreshGames({ output, fetchCatalog: unavailable, log }), /No valid cached snapshot/);
});
