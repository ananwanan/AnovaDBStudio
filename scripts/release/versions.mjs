import { readFileSync } from "node:fs";

export function stableVersion() {
  const { version } = JSON.parse(readFileSync("package.json", "utf8"));
  const cargoVersions = ["src-tauri", "crates/anovadbstudio-gpui"].map(dir => {
    const cargo = readFileSync(`${dir}/Cargo.toml`, "utf8");
    return /^version = "([^"]+)"$/m.exec(cargo)?.[1];
  });
  if (typeof version !== "string" ||
      !/^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/.test(version) ||
      cargoVersions.some(v => v !== version)) {
    throw new Error("A stable version must match in package.json and both desktop Cargo manifests");
  }
  return version;
}
