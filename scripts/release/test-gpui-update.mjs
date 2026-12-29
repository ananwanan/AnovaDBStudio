// Local/CI round-trip with an ephemeral key, never the maintainer's key.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { signPortable } from "./gpui-update.mjs";

const dir = await mkdtemp(join(tmpdir(), "gpui-sign-"));
try {
  const key = join(dir, "temporary.key");
  const password = randomUUID();
  const clean = { ...process.env };
  for (const k of Object.keys(clean)) if (k.startsWith("TAURI_SIGNING_")) delete clean[k];
  execFileSync(process.execPath, [
    "node_modules/@tauri-apps/cli/tauri.js", "signer", "generate", "--ci", "-p", password, "-w", key,
  ], { env: clean, stdio: "ignore" });

  const binary = join(dir, "fixture");
  const directory = join(dir, "package");
  await writeFile(binary, "inert GPUI release test");
  const { manifest } = await signPortable(binary, directory, {
    ...clean, TAURI_SIGNING_PRIVATE_KEY_PATH: key, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password,
  });
  assert.equal(JSON.parse(await readFile(manifest, "utf8")).size, (await readFile(binary)).length);
  execFileSync("cargo", [
    "test", "--locked", "-p", "anovadbstudio-gpui", "--features", "signed-updater", "--lib",
    "verify_signed_distribution", "--", "--ignored",
  ], { stdio: "inherit", env: {
    ...clean,
    GPUI_DISTRIBUTION: directory,
    ANANDB_UPDATE_URL: "https://example.invalid/latest.json",
    ANANDB_UPDATE_PUBLIC_KEY: (await readFile(key + ".pub", "utf8")).trim(),
  } });
} finally {
  await rm(dir, { force: true, recursive: true });
}
