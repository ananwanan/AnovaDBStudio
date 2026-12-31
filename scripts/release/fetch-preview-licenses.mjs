// Explicit maintenance step. Downloads only license texts from pinned upstream
// revisions; normal packaging uses the checked-in copies without network access.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";

const root = "scripts/release/preview-licenses";
await mkdir(root, { recursive: true });
const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--locked", "--offline", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"], { maxBuffer: 32 * 1024 * 1024 }));
const tree = execFileSync("cargo", ["tree", "--locked", "--offline", "-p", "anovadbstudio-gpui", "--target", "x86_64-pc-windows-msvc", "--edges", "normal,build", "--prefix", "none", "--format", "{p}"], { encoding: "utf8" });
const selected = new Set([...tree.matchAll(/^(\S+) v(\S+)/gm)].map(m => `${m[1]}@${m[2]}`));
const missing = [];
for (const pkg of metadata.packages.filter(p => p.source && selected.has(`${p.name}@${p.version}`))) {
  const files = await readdir(dirname(pkg.manifest_path));
  if (!files.some(f => /^(licen[cs]e|copying|copyright|notice|unlicense)/i.test(f))) missing.push(pkg);
}
const previous = await readFile(join(root, "sources.json"), "utf8").then(JSON.parse).catch(() => ({ entries: [] }));
const entries = previous.entries;
const failed = [];
async function fetchPackage(pkg) {
  const id = `${pkg.name}@${pkg.version}`;
  if (entries.some(entry => entry.package === id)) return;
  const vcs = await readFile(join(dirname(pkg.manifest_path), ".cargo_vcs_info.json"), "utf8").then(JSON.parse).catch(() => null);
  const repo = /^https:\/\/github.com\/([^/]+\/[^/#]+)/.exec(pkg.repository || "")?.[1].replace(/\.git$/, "");
  if (!repo || !vcs?.git?.sha1) { failed.push(id); return; }
  const folders = [...new Set([vcs.path_in_vcs, ""].filter(v => v !== undefined))];
  const names = ["LICENSE", "LICENSE-MIT", "LICENSE-APACHE", "LICENSE.md", "LICENSE.txt", "COPYING", "UNLICENSE"];
  for (const folder of folders) {
    for (const name of names) {
      const url = `https://raw.githubusercontent.com/${repo}/${vcs.git.sha1}/${folder ? folder + "/" : ""}${name}`;
      const response = await fetch(url, { signal: AbortSignal.timeout(15000) }).catch(() => null);
      if (!response?.ok) continue;
      const bytes = Buffer.from(await response.arrayBuffer());
      if (bytes.length < 100 || bytes.length > 100000 || bytes.toString().includes("<html")) continue;
      const file = `${pkg.name}-${pkg.version}-${name.replace(/[^a-zA-Z0-9.-]/g, "_")}`;
      await writeFile(join(root, file), bytes);
      entries.push({ package: id, file, url, sha256: createHash("sha256").update(bytes).digest("hex") });
      console.log(`Collected ${id}: ${name}`);
      return;
    }
  }
  failed.push(id);
}
for (let i = 0; i < missing.length; i += 6) await Promise.all(missing.slice(i, i + 6).map(fetchPackage));
entries.sort((a, b) => a.package.localeCompare(b.package));
await writeFile(join(root, "sources.json"), JSON.stringify({ entries, unresolved: failed.sort() }, null, 2) + "\n");
console.log(JSON.stringify({ collected: entries.length, unresolved: failed }));
