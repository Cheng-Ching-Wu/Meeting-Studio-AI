// Gathers what the installer ships next to the app into
// src-tauri/bundle-resources/ (git-ignored), for `pnpm bundle`:
//
//   engine/   the AI engine project: pyproject.toml, uv.lock, src/
//             (Python itself is installed on first run, see engine/setup.rs)
//   uv/       uv.exe, which performs that installation
//   ffmpeg/   ffmpeg.exe, ffprobe.exe and their DLLs (LGPL build) + LICENSE.txt
//   THIRD_PARTY_LICENSES.md
//
// Sources: the repository's engine/, uv.exe from UV_EXE or PATH, and the
// newest .tools/ffmpeg/*-lgpl-shared-* build. Nothing is downloaded.
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readdirSync, rmSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, "src-tauri", "bundle-resources");

function fail(message) {
  console.error(`prepare-bundle: ${message}`);
  process.exit(1);
}

function findUv() {
  if (process.env.UV_EXE) return process.env.UV_EXE;
  try {
    const found = execFileSync("where", ["uv.exe"], { encoding: "utf8" }).split(/\r?\n/)[0]?.trim();
    if (found) return found;
  } catch {
    /* not on PATH */
  }
  fail("uv.exe not found; set UV_EXE or put uv on PATH (https://docs.astral.sh/uv/)");
}

function findFfmpeg() {
  const tools = join(root, ".tools", "ffmpeg");
  const builds = existsSync(tools) ? readdirSync(tools).filter((d) => d.includes("lgpl-shared")).sort() : [];
  const newest = builds.at(-1);
  if (!newest) fail(".tools/ffmpeg/*-lgpl-shared-* not found (an LGPL shared build of FFmpeg)");
  return join(tools, newest);
}

// createUpdaterArtifacts (tauri.bundle.conf.json) signs the installer for the
// in-app updater; fail now rather than after a ten-minute build.
if (!process.env.TAURI_SIGNING_PRIVATE_KEY) {
  fail(
    "TAURI_SIGNING_PRIVATE_KEY is not set. Set it to the content of the updater signing key " +
      "(and TAURI_SIGNING_PRIVATE_KEY_PASSWORD), see README \"建置安裝檔\".",
  );
}

rmSync(out, { recursive: true, force: true });

// Engine project, without caches or the development environment.
const engine = join(root, "engine");
mkdirSync(join(out, "engine"), { recursive: true });
for (const f of ["pyproject.toml", "uv.lock"]) cpSync(join(engine, f), join(out, "engine", f));
cpSync(join(engine, "src"), join(out, "engine", "src"), {
  recursive: true,
  filter: (src) => !src.includes("__pycache__") && !src.endsWith(".pyc"),
});

const uv = findUv();
mkdirSync(join(out, "uv"), { recursive: true });
cpSync(uv, join(out, "uv", "uv.exe"));
const uvVersion = execFileSync(uv, ["--version"], { encoding: "utf8" }).trim();

const ffmpeg = findFfmpeg();
mkdirSync(join(out, "ffmpeg"), { recursive: true });
for (const f of readdirSync(join(ffmpeg, "bin"))) {
  if (f === "ffplay.exe") continue; // a player; the app does not use it
  cpSync(join(ffmpeg, "bin", f), join(out, "ffmpeg", f));
}
cpSync(join(ffmpeg, "LICENSE.txt"), join(out, "ffmpeg", "LICENSE.txt"));

// Notices for everything the installer distributes.
cpSync(join(root, "THIRD_PARTY_LICENSES.md"), join(out, "THIRD_PARTY_LICENSES.md"));

const size = (dir) =>
  readdirSync(dir, { withFileTypes: true }).reduce(
    (n, e) => n + (e.isDirectory() ? size(join(dir, e.name)) : statSync(join(dir, e.name)).size),
    0,
  );
console.log(`prepare-bundle: ${uvVersion}; FFmpeg ${ffmpeg.split(/[\\/]/).pop()}; ${(size(out) / 1e6).toFixed(0)} MB in ${out}`);
