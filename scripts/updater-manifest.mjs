// Prints the updater manifest (latest.json) for a built installer.
// Env: VERSION, URL (where the installer will be downloaded), SIG_FILE.
// The notes are the version's section of CHANGELOG.md, if there is one.
import { readFileSync } from "node:fs";

const { VERSION, URL, SIG_FILE } = process.env;
if (!VERSION || !URL || !SIG_FILE) {
  console.error("updater-manifest: VERSION, URL and SIG_FILE are required");
  process.exit(1);
}

function notes(version) {
  const lines = readFileSync(new globalThis.URL("../CHANGELOG.md", import.meta.url), "utf8").split(/\r?\n/);
  const start = lines.findIndex((l) => l.startsWith(`## [${version}]`));
  if (start < 0) return `Meeting Studio AI ${version}`;
  const end = lines.findIndex((l, i) => i > start && l.startsWith("## "));
  return lines.slice(start + 1, end < 0 ? undefined : end).join("\n").trim();
}

const manifest = {
  version: VERSION,
  notes: notes(VERSION),
  pub_date: new Date().toISOString(),
  platforms: {
    "windows-x86_64": { signature: readFileSync(SIG_FILE, "utf8").trim(), url: URL },
  },
};
console.log(JSON.stringify(manifest, null, 2));
