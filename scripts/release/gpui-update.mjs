// Run on the target platform after signing the portable executable with the
// platform's code-signing tools. No release upload or installer is performed.
import { execFileSync } from "node:child_process";
import { constants } from "node:fs";
import { copyFile, mkdir, readFile, stat, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { stableVersion } from "./versions.mjs";

function nativePlatform() {
  const os = { win32: "windows", linux: "linux", darwin: "macos" }[process.platform];
  const arch = { x64: "x86_64", arm64: "aarch64" }[process.arch];
  if (!os || !arch) throw new Error("Unsupported native platform");
  return `${os}-${arch}`;
}

export async function signPortable(binary, directory, env) {
  if (!env.TAURI_SIGNING_PRIVATE_KEY && !env.TAURI_SIGNING_PRIVATE_KEY_PATH) {
    throw new Error("Missing protected signing key");
  }
  const version = stableVersion();
  const platform = nativePlatform();
  const asset = `anovadbstudio-gpui-${version}-${platform}${process.platform === "win32" ? ".exe" : ""}`;
  const file = join(directory, asset);
  const meta = await stat(binary);
  if (!meta.isFile() || !meta.size || meta.size > 128 * 1024 * 1024) {
    throw new Error("Invalid native executable size");
  }
  await mkdir(directory);
  await copyFile(binary, file, constants.COPYFILE_EXCL);
  execFileSync(process.execPath, [
    "node_modules/@tauri-apps/cli/tauri.js", "signer", "sign", "--app-version", version, file,
  ], { env, stdio: "ignore" });
  const signature = (await readFile(file + ".sig", "utf8")).trim();
  const trusted = Buffer.from(signature, "base64").toString("utf8").split(/\r?\n/)[2];
  if (!trusted?.endsWith(`\tfile:${asset}\tversion:${version}`)) {
    throw new Error("Expected a platform and version-bound GPUI signature");
  }
  const manifest = join(directory, `gpui-${platform}.json`);
  await writeFile(manifest, JSON.stringify({ version, size: meta.size, signature }) + "\n", { flag: "wx" });
  return { file, manifest };
}

if (resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (!process.env.ANANDB_UPDATE_URL || !process.env.ANANDB_UPDATE_PUBLIC_KEY) {
    throw new Error("Missing GPUI update configuration");
  }
  const suffix = process.platform === "win32" ? ".exe" : "";
  const binary = resolve(`target/release/anovadbstudio-gpui${suffix}`);
  const probe = JSON.parse(execFileSync(binary, ["--gpui-update-info"], {
    encoding: "utf8", timeout: 10_000,
    env: { PATH: process.env.PATH, SystemRoot: process.env.SystemRoot },
  }));
  if (!probe.enabled || probe.version !== stableVersion() || probe.platform !== nativePlatform() ||
      probe.url !== process.env.ANANDB_UPDATE_URL || probe.publicKey !== process.env.ANANDB_UPDATE_PUBLIC_KEY) {
    throw new Error("Rebuild the current native release with the expected signing configuration");
  }
  await mkdir("release-artifacts", { recursive: true });
  await signPortable(binary, "release-artifacts/gpui", process.env);
}
