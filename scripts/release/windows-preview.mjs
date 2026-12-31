// Windows x64 GPUI preview packaging. Does not create tags or publish releases.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { constants } from "node:fs";
import { copyFile, cp, mkdir, readFile, readdir, stat, writeFile } from "node:fs/promises";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { stableVersion } from "./versions.mjs";

const target = "x86_64-pc-windows-msvc";
const sha256 = bytes => createHash("sha256").update(bytes).digest("hex");
const run = (file, args, options = {}) => execFileSync(file, args, {
  encoding: "utf8", maxBuffer: 32 * 1024 * 1024, ...options,
});

export async function filesUnder(directory, prefix = "") {
  const files = [];
  for (const entry of await readdir(join(directory, prefix), { withFileTypes: true })) {
    const name = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...await filesUnder(directory, name));
    else if (entry.isFile()) files.push(name);
    else throw new Error(`Unsupported file type: ${name}`);
  }
  return files.sort();
}

export async function writeChecksums(directory) {
  const lines = [];
  for (const name of await filesUnder(directory)) {
    if (name === "FILES.sha256") continue;
    if (/[\r\n\\]/.test(name)) throw new Error("Invalid checksum filename");
    lines.push(`${sha256(await readFile(join(directory, name)))}  ${name}`);
  }
  await writeFile(join(directory, "FILES.sha256"), lines.join("\n") + "\n", { flag: "wx" });
}

export async function verifyDirectory(directory) {
  const lines = (await readFile(join(directory, "FILES.sha256"), "utf8")).trim().split("\n");
  const expected = new Set(["FILES.sha256"]);
  for (const line of lines) {
    const match = /^([a-f0-9]{64})  ([^\r\n\\]+)$/.exec(line);
    if (!match || match[2].split("/").some(p => !p || p === "." || p === ".." || p.includes(":")) || expected.has(match[2])) {
      throw new Error("Invalid or duplicate checksum entry");
    }
    const [, hash, name] = match;
    if (sha256(await readFile(join(directory, name))) !== hash) throw new Error(`Checksum mismatch: ${name}`);
    expected.add(name);
  }
  const actual = await filesUnder(directory);
  if (actual.length !== expected.size || actual.some(name => !expected.has(name))) throw new Error("Unexpected package files");
  return actual.length;
}

export function inspectExecutable(bytes) {
  if (bytes.length < 256 || bytes.toString("ascii", 0, 2) !== "MZ") throw new Error("Not a PE executable");
  const pe = bytes.readUInt32LE(0x3c);
  if (pe + 264 > bytes.length || bytes.toString("ascii", pe, pe + 4) !== "PE\0\0" ||
      bytes.readUInt16LE(pe + 4) !== 0x8664 || bytes.readUInt16LE(pe + 24) !== 0x20b ||
      bytes.readUInt16LE(pe + 24 + 68) !== 2) throw new Error("Expected an x64 Windows GUI executable");
  const count = bytes.readUInt16LE(pe + 6);
  const sectionStart = pe + 24 + bytes.readUInt16LE(pe + 20);
  function offset(rva) {
    for (let i = 0; i < count; i++) {
      const section = sectionStart + i * 40;
      if (section + 40 > bytes.length) throw new Error("Truncated PE section");
      const start = bytes.readUInt32LE(section + 12);
      const length = bytes.readUInt32LE(section + 16);
      if (rva >= start && rva < start + length) {
        const result = bytes.readUInt32LE(section + 20) + rva - start;
        if (result >= bytes.length) break;
        return result;
      }
    }
    throw new Error("Invalid PE address");
  }
  const imports = [];
  const importRva = bytes.readUInt32LE(pe + 24 + 120);
  for (let cursor = offset(importRva); cursor + 20 <= bytes.length; cursor += 20) {
    const nameRva = bytes.readUInt32LE(cursor + 12);
    if (!nameRva) return imports.sort();
    const start = offset(nameRva);
    const end = bytes.indexOf(0, start);
    if (end < 0 || end - start > 256) throw new Error("Invalid DLL name");
    imports.push(bytes.toString("ascii", start, end).toLowerCase());
  }
  throw new Error("Unterminated PE imports");
}

export function createArchive(payload, archive) {
  run("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command",
    "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::CreateFromDirectory($env:PREVIEW_PAYLOAD,$env:PREVIEW_ARCHIVE,[System.IO.Compression.CompressionLevel]::Optimal,$true)"],
  { env: { ...process.env, PREVIEW_PAYLOAD: resolve(payload), PREVIEW_ARCHIVE: resolve(archive) } });
}

async function collectLicenses(directory) {
  const metadata = JSON.parse(run("cargo", ["metadata", "--locked", "--offline", "--format-version", "1", "--filter-platform", target]));
  const tree = run("cargo", ["tree", "--locked", "--offline", "-p", "anovadbstudio-gpui", "--target", target, "--edges", "normal,build", "--prefix", "none", "--format", "{p}"]);
  const selected = new Set([...tree.matchAll(/^(\S+) v(\S+)/gm)].map(m => `${m[1]}@${m[2]}`));
  const supplements = JSON.parse(await readFile("scripts/release/preview-licenses/sources.json", "utf8"));
  const inventory = [];
  for (const pkg of metadata.packages.filter(p => p.source && selected.has(`${p.name}@${p.version}`)).sort((a, b) => `${a.name}@${a.version}`.localeCompare(`${b.name}@${b.version}`))) {
    const id = `${pkg.name}@${pkg.version}`;
    const source = dirname(pkg.manifest_path);
    const destination = join(directory, "licenses", `${pkg.name}-${pkg.version}`);
    await mkdir(destination, { recursive: true });
    const files = (await filesUnder(source)).filter(name => /^(licen[cs]e|copying|copyright|notice|unlicense)(?:[._-]|$)/i.test(basename(name)));
    if (pkg.license_file) {
      const name = relative(source, resolve(source, pkg.license_file)).split(sep).join("/");
      if (name.startsWith("../")) throw new Error(`License outside crate: ${id}`);
      if (!files.includes(name)) files.push(name);
    }
    for (const name of files) {
      await mkdir(dirname(join(destination, name)), { recursive: true });
      await copyFile(join(source, name), join(destination, name), constants.COPYFILE_EXCL);
    }
    const extra = supplements.entries.filter(entry => entry.package === id);
    for (const entry of extra) {
      const data = await readFile(join("scripts/release/preview-licenses", entry.file));
      if (sha256(data) !== entry.sha256) throw new Error(`Changed supplemental license: ${id}`);
      await writeFile(join(destination, entry.file), data, { flag: "wx" });
    }
    if (extra.length) {
      await copyFile(pkg.manifest_path, join(destination, "Cargo.toml"), constants.COPYFILE_EXCL);
      const readme = join(source, "README.md");
      if (await stat(readme).then(s => s.isFile()).catch(() => false)) await copyFile(readme, join(destination, "README.md"), constants.COPYFILE_EXCL);
    }
    if (!files.length && !extra.length) throw new Error(`Missing license text: ${id}`);
    // Include the exact published source of MPL-covered code with its notices.
    if (pkg.license?.includes("MPL-2.0")) await cp(source, join(destination, "source"), { recursive: true, errorOnExist: true, force: false });
    inventory.push({ name: pkg.name, version: pkg.version, license: pkg.license, authors: pkg.authors, repository: pkg.repository,
      licenseFiles: files, supplementalSources: extra, sourceIncluded: Boolean(pkg.license?.includes("MPL-2.0")) });
  }
  for (const entry of supplements.entries.filter(entry => entry.package.startsWith("asset:") || entry.package.startsWith("standard:"))) {
    const data = await readFile(join("scripts/release/preview-licenses", entry.file));
    if (sha256(data) !== entry.sha256) throw new Error(`Changed license: ${entry.file}`);
    await writeFile(join(directory, "licenses", entry.file), data, { flag: "wx" });
  }
  await writeFile(join(directory, "third-party-inventory.json"), JSON.stringify(inventory, null, 2) + "\n", { flag: "wx" });
  await writeFile(join(directory, "THIRD-PARTY-NOTICES.md"), [
    "# Third-party notices", "",
    "This inventory conservatively includes Windows normal and build dependencies (including procedural macros). It is not a claim that every package is linked into the executable.",
    "Original license, copyright and NOTICE files are preserved under licenses/. Supplemental texts include pinned source URLs and SHA-256 hashes in third-party-inventory.json.",
    "The unmodified source of MPL-2.0 option-ext is included under its license directory. SQLite's public-domain declaration is included separately. Embedded Lucide icons retain the Lucide/Feather ISC/MIT notices. Windows system fonts and the Microsoft Visual C++ runtime are not redistributed.",
    "", "| Package | Declared license |", "| --- | --- |",
    ...inventory.map(p => `| ${p.name} ${p.version} | ${p.license || "See license file"} |`), "",
  ].join("\n"), { flag: "wx" });
  return inventory.length;
}

async function pack(preview, output) {
  if (process.platform !== "win32" || process.arch !== "x64") throw new Error("Run packaging on Windows x64");
  if (!/^[1-9]\d*$/.test(preview)) throw new Error("Preview number must be a positive integer");
  const version = stableVersion();
  const name = `AnovaDBStudio-GPUI-${version}-preview.${preview}-windows-x64`;
  const directory = resolve(output || `release-artifacts/${name}`);
  await mkdir(dirname(directory), { recursive: true });
  await mkdir(directory); // Never overwrite an earlier acceptance artifact.
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (/^CARGO_PROFILE_RELEASE_|^ANANDB_UPDATE_|^RUSTFLAGS$|^CARGO_ENCODED_RUSTFLAGS$/.test(key)) delete env[key];
  }
  run("cargo", ["build", "--locked", "--release", "-p", "anovadbstudio-gpui", "--no-default-features", "--message-format=json"], {
    env, stdio: ["ignore", "pipe", "inherit"],
  }).split("\n").filter(Boolean).map(line => JSON.parse(line)).filter(event => event.reason === "compiler-artifact" && event.target.name === "anovadbstudio-gpui" && event.executable).forEach(event => {
    env.PREVIEW_BINARY = event.executable;
  });
  if (!env.PREVIEW_BINARY) throw new Error("Cargo did not produce the GPUI executable");
  const binary = resolve(env.PREVIEW_BINARY);
  const probe = JSON.parse(run(binary, ["--gpui-update-info"], { timeout: 10000 }));
  if (probe.enabled || probe.url || probe.publicKey || probe.version !== version || probe.platform !== "windows-x86_64") throw new Error("Unexpected binary version, platform or update configuration");
  const bytes = await readFile(binary);
  const imports = inspectExecutable(bytes);
  const systemDlls = new Set("kernel32.dll bcryptprimitives.dll crypt32.dll secur32.dll user32.dll oleaut32.dll ntdll.dll bcrypt.dll advapi32.dll combase.dll ws2_32.dll userenv.dll shell32.dll dwmapi.dll dxgi.dll d3d11.dll ole32.dll dwrite.dll icuuc.dll comctl32.dll gdi32.dll dcomp.dll imm32.dll vcruntime140.dll".split(" "));
  if (imports.some(name => !systemDlls.has(name) && !/^api-ms-win-[a-z0-9-]+\.dll$/.test(name))) throw new Error(`Review changed runtime dependencies: ${imports.join(", ")}`);
  const payload = join(directory, name);
  await mkdir(payload);
  await copyFile(binary, join(payload, "anovadbstudio-gpui.exe"), constants.COPYFILE_EXCL);
  for (const [source, destination] of [
    ["LICENSE", "LICENSE"], ["NOTICE", "NOTICE"],
    ["docs/release/windows-gpui-preview-readme.md", "README.md"],
    ["docs/release/windows-gpui-preview-notes.md", "RELEASE-NOTES.md"],
    ["docs/user-guide/native-workbench.md", "USER-GUIDE.md"],
    ["scripts/release/start-gpui-preview.cmd", "Start-Preview.cmd"],
  ]) await copyFile(source, join(payload, destination), constants.COPYFILE_EXCL);
  const packageCount = await collectLicenses(payload);
  const sourceFiles = run("git", ["ls-files", "--cached", "--others", "--exclude-standard", "-z", "--", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "package.json", ".cargo", "crates", "compat", "src-tauri/src/diagnostics.rs", "src-tauri/icons/icon.ico", "scripts/release", "LICENSE", "NOTICE", "docs/release/windows-gpui-preview-notes.md", "docs/release/windows-gpui-preview-readme.md", "docs/user-guide/native-workbench.md"]).split("\0").filter(Boolean).sort();
  const sourceHashes = {};
  for (const file of new Set(sourceFiles)) sourceHashes[file] = sha256(await readFile(file));
  const manifest = { schema: 1, product: "AnovaDBStudio GPUI", channel: "preview", preview: Number(preview),
    version, releaseTag: `v${version}-gpui-preview.${preview}`, target,
    builtAt: new Date().toISOString(), gitRevision: run("git", ["rev-parse", "HEAD"]).trim(),
    workingTreeModified: Boolean(run("git", ["status", "--porcelain"]).trim()),
    rustc: run("rustc", ["--version"]).trim(), profile: "release (repository LTO settings)",
    updaterEnabled: false, codeSigning: "unsigned preview; not a signed update artifact",
    executable: { name: "anovadbstudio-gpui.exe", sha256: sha256(bytes), size: bytes.length, imports },
    prerequisites: ["Windows 11 x64 (validated host); Windows 10 1903+ x64 not yet validated", "Microsoft Visual C++ v14 x64 runtime", "D3D11-compatible graphics driver"],
    thirdPartyPackages: packageCount, sourceHashes };
  await writeFile(join(payload, "package-manifest.json"), JSON.stringify(manifest, null, 2) + "\n", { flag: "wx" });
  await writeChecksums(payload);
  await verifyDirectory(payload);
  const archive = join(directory, name + ".zip");
  createArchive(payload, archive);
  await writeFile(join(directory, "SHA256SUMS.txt"), `${sha256(await readFile(archive))}  ${basename(archive)}\n`, { flag: "wx" });
  console.log(JSON.stringify({ archive, payload, packageCount, executable: manifest.executable.sha256 }, null, 2));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv[2] === "pack") await pack(process.argv[3] || "1", process.argv[4]);
  else if (process.argv[2] === "verify" && process.argv[3]) console.log(`Verified ${await verifyDirectory(resolve(process.argv[3]))} files`);
  else throw new Error("Usage: node scripts/release/windows-preview.mjs pack [preview-number] [new-output-directory] | verify extracted-directory");
}
