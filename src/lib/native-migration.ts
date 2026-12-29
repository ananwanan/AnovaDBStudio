import type { SqliteConnectionInfo } from "@/services/ipc-contract";
import type { RemoteConnection } from "@/services/remote-protocol";
import { organizationForExport } from "@/stores/connection-organization";
import type { HistoryMode } from "@/stores/query-history";
import type { SqlSnippet } from "@/stores/sql-snippets";
import type { CommandShortcut, Language } from "@/stores/workbench-preferences";
import type { ResolvedTheme } from "./theme";
import { savedNativeLayout } from "./native-layout";

interface ExportSelection {
  preferences: {
    language: Language;
    theme: ResolvedTheme;
    commandShortcut: CommandShortcut;
    history: HistoryMode;
  } | null;
  sqlite: readonly SqliteConnectionInfo[];
  remote: readonly RemoteConnection[];
  snippets: readonly SqlSnippet[];
  includeLayout?: boolean;
}

// Rebuild each record from an explicit allowlist. Storage entries may have extra
// fields, and session IDs, credentials and file grants must never travel with them.
export async function nativeMigrationJson({ preferences, sqlite, remote, snippets, includeLayout }: ExportSelection) {
  const layout = includeLayout ? savedNativeLayout() : undefined;
  if (includeLayout && !layout) throw new Error("The saved layout is no longer available");
  const local = await Promise.all(sqlite.map(async ({ path, readOnly }) => ({
    name: path.split(/[/\\]/).pop() || "SQLite",
    ...await organizationForExport(path),
    endpoint: { engine: "sqlite", path, read_only: readOnly },
  })));
  const servers = remote.filter(connection => connection.connected).map(({ config, info, ssh }) => {
    if (ssh === undefined) throw new Error("Missing route metadata");
    const { host, port, database, username, tls, connectTimeoutMs } = config;
    if (/[/\\@]/.test(host) || database.includes("://") || username.includes("://") ||
      (ssh && (/[/\\@]/.test(ssh.host) || ssh.username.includes("://")))) {
      throw new Error("Cannot export connection URLs");
    }
    return {
      name: `${database} @ ${host}`, group: "", favorite: false,
      endpoint: {
        engine: "remote", dialect: info.dialect,
        config: { host, port, database, username, tls, connectTimeoutMs },
        ssh: ssh && {
          host: ssh.host, port: ssh.port, username: ssh.username,
          private_key: ssh.privateKey, custom_hosts: ssh.customHosts,
        },
      },
    };
  });
  return JSON.stringify({
    format: "anovadbstudio-webview", version: 1,
    preferences: preferences && {
      language: preferences.language, theme: preferences.theme,
      commandShortcut: preferences.commandShortcut, history: preferences.history,
    },
    profiles: [...local, ...servers],
    layout,
    snippets: snippets.map(({ name, sql, favorite }) => ({ name, sql, favorite })),
  });
}
