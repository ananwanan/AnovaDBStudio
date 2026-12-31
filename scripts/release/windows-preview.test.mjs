import assert from "node:assert/strict";
import { mkdtemp, mkdir, writeFile, readFile, rm } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import test from "node:test";
import { execFileSync } from "node:child_process";
import { createArchive, inspectExecutable, verifyDirectory, writeChecksums } from "./windows-preview.mjs";

test("Windows ZIP round trip preserves Unicode paths and package checksums", { skip: process.platform !== "win32" }, async t => {
  const root = await mkdtemp(join(tmpdir(), "gpui-zip-test-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const payload = join(root, "preview space");
  const archive = join(root, "preview.zip");
  const extracted = join(root, "extracted");
  await mkdir(payload);
  await writeFile(join(payload, "Unicode-中文.txt"), "UTF-8 fixture");
  await writeChecksums(payload);
  createArchive(payload, archive);
  execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command",
    "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::ExtractToDirectory($env:PREVIEW_ARCHIVE,$env:PREVIEW_EXTRACTED)"],
  { env: { ...process.env, PREVIEW_ARCHIVE: archive, PREVIEW_EXTRACTED: extracted } });
  assert.equal(await verifyDirectory(join(extracted, "preview space")), 2);
  assert.equal(await readFile(join(extracted, "preview space", "Unicode-中文.txt"), "utf8"), "UTF-8 fixture");
  assert.throws(() => createArchive(payload, archive));
});

test("package verification rejects corruption, extra files and path traversal", async t => {
  const root = await mkdtemp(join(tmpdir(), "gpui-package-test-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, "licenses"));
  await writeFile(join(root, "app.exe"), "fixture");
  await writeFile(join(root, "licenses", "NOTICE"), "fixture notice");
  await writeChecksums(root);
  const checksums = await readFile(join(root, "FILES.sha256"), "utf8");
  assert.equal(await verifyDirectory(root), 3);
  await assert.rejects(writeChecksums(root), /EEXIST/);
  await writeFile(join(root, "app.exe"), "tampered");
  await assert.rejects(verifyDirectory(root), /Checksum mismatch/);
  await writeFile(join(root, "app.exe"), "fixture");
  await writeFile(join(root, "unexpected.txt"), "extra");
  await assert.rejects(verifyDirectory(root), /Unexpected/);
  await rm(join(root, "unexpected.txt"));
  await writeFile(join(root, "FILES.sha256"), checksums.replace("app.exe", "../app.exe"));
  await assert.rejects(verifyDirectory(root), /Invalid/);
  await writeFile(join(root, "FILES.sha256"), checksums + checksums.split("\n")[0] + "\n");
  await assert.rejects(verifyDirectory(root), /duplicate/);
});

test("PE inspection rejects non-executables, truncated headers and wrong architecture", () => {
  assert.throws(() => inspectExecutable(Buffer.from("not a program")), /PE/);
  const data = Buffer.alloc(512);
  data.write("MZ"); data.writeUInt32LE(400, 0x3c);
  assert.throws(() => inspectExecutable(data), /x64/);
  data.writeUInt32LE(64, 0x3c); data.write("PE\0\0", 64);
  data.writeUInt16LE(0xaa64, 68);
  assert.throws(() => inspectExecutable(data), /x64/);
});
