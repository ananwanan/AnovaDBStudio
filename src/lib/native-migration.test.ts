import { afterEach, describe, expect, it, vi } from "vitest";
import fixture from "../../tests/integration/gpui-migration.json";
import { nativeMigrationJson } from "./native-migration";
import { organizeConnection } from "@/stores/connection-organization";
import { decodeRemoteConnection } from "@/services/remote-protocol";

const capabilities = { query: true, browse: true, transactions: true, editableRows: true, schemaDesigner: true, explain: true };
const server = decodeRemoteConnection({
  id: "session", connected: true, password: "never-export",
  info: { dialect: "postgresql", database: "reports", version: "1", capabilities },
  config: { ...fixture.profiles[0].endpoint.config, password: "never-export" },
  ssh: {
    host: "jump.internal", port: 22, username: "developer", privateKey: true, customHosts: true,
    keyToken: "never-export", passphrase: "never-export", knownHostsToken: "never-export",
  },
});

describe("native migration export", () => {
  afterEach(() => { vi.unstubAllGlobals(); });
  it("matches the file consumed by GPUI without copying unknown storage or credential fields", async () => {
    const snippet = { id: "s", ...fixture.snippets[0], extra: "never-export" };
    const data = await nativeMigrationJson({
      preferences: { theme: "light", language: "en", history: "disabled", commandShortcut: "k" },
      remote: [server, { ...server, connected: false }], snippets: [snippet], sqlite: [],
    });
    expect(JSON.parse(data)).toEqual(fixture);
  });

  it("resolves favorites by the original path hash and keeps read-only mode", async () => {
    vi.stubGlobal("localStorage", { setItem: vi.fn() });
    const path = "/tmp/实测.db";
    await organizeConnection(path, { favorite: true, group: "组" });
    const data = await nativeMigrationJson({
      preferences: null, remote: [], snippets: [], sqlite: [{ id: "internal", path, readOnly: true }],
    });
    expect(JSON.parse(data).profiles).toEqual([{
      name: "实测.db", group: "组", favorite: true,
      endpoint: { engine: "sqlite", path, read_only: true },
    }]);
  });

  it("never converts unknown routes to direct or exports connection URLs", async () => {
    expect(() => decodeRemoteConnection({ ...server, ssh: { privateKey: false } })).toThrow();
    for (const remote of [
      { ...server, ssh: undefined },
      { ...server, config: { ...server.config, host: "postgresql://user:unwanted@example.test" } },
    ]) {
      await expect(nativeMigrationJson({
        preferences: null, sqlite: [], snippets: [], remote: [remote],
      })).rejects.toThrow();
    }
  });
});
