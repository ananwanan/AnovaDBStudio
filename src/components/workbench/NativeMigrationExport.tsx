import { useState } from "react";
import { Button } from "@/components/ui/button";
import { useTheme } from "@/components/theme-provider";
import { useWorkbenchText } from "@/i18n/workbench";
import { nativeMigrationJson } from "@/lib/native-migration";
import { savedNativeLayout } from "@/lib/native-layout";
import { resolveTheme } from "@/lib/theme";
import { saveWorkbenchFile } from "@/services/workbench-files";
import { useRemoteConnections } from "@/stores/remote-workspace";
import { useSqlExecution } from "@/stores/sql-execution";
import { useSqlSnippets } from "@/stores/sql-snippets";
import { useSqliteWorkspace } from "@/stores/sqlite-workspace";
import { useWorkbenchPreferences } from "@/stores/workbench-preferences";

export function NativeMigrationExport() {
  const text = useWorkbenchText();
  const { theme } = useTheme();
  const { language, commandShortcut } = useWorkbenchPreferences();
  const { historyMode } = useSqlExecution();
  const snippets = useSqlSnippets();
  const { connections } = useSqliteWorkspace();
  const remote = useRemoteConnections();
  const count = connections.length + remote.filter(item => item.connected).length;
  const [settings, setSettings] = useState(true);
  const [layoutAvailable] = useState(() => !!savedNativeLayout());
  const [layout, setLayout] = useState(false);
  const [profiles, setProfiles] = useState(false);
  const [sql, setSql] = useState(false);
  const [saving, setSaving] = useState(false);
  const [state, setState] = useState<"saved" | "failed" | null>(null);

  async function save() {
    setSaving(true);
    setState(null);
    try {
      const data = await nativeMigrationJson({
        preferences: settings ? {
          language, commandShortcut, history: historyMode,
          theme: resolveTheme(theme, window.matchMedia("(prefers-color-scheme: dark)").matches),
        } : null,
        sqlite: profiles ? connections : [],
        remote: profiles ? remote : [],
        snippets: sql ? snippets : [],
        includeLayout: layout,
      });
      if (await saveWorkbenchFile("migration", data)) setState("saved");
    } catch {
      setState("failed");
    } finally {
      setSaving(false);
    }
  }

  return <fieldset className="w-full space-y-2 border-t pt-2" disabled={saving}>
    <legend className="pr-2 font-medium">{text.nativeMigration}</legend>
    <p className="text-muted-foreground">{text.migrationNotice}</p>
    <div className="flex flex-wrap items-center gap-3">
      <label className="flex items-center gap-1">
        <input type="checkbox" checked={settings} onChange={event => setSettings(event.target.checked)} />
        {text.settings}
      </label>
      <label className="flex items-center gap-1" title={text.layoutNotice}>
        <input type="checkbox" disabled={!layoutAvailable} checked={layout} onChange={event => setLayout(event.target.checked)} />
        {text.migrationLayout}
      </label>
      <label className="flex items-center gap-1">
        <input type="checkbox" disabled={!count} checked={profiles} onChange={event => setProfiles(event.target.checked)} />
        {text.openProfiles} ({count})
      </label>
      <label className="flex items-center gap-1">
        <input type="checkbox" disabled={!snippets.length} checked={sql} onChange={event => setSql(event.target.checked)} />
        {text.migrationSnippets} ({snippets.length})
      </label>
      <Button size="xs" variant="outline" disabled={saving || !(settings || layout || profiles && count || sql && snippets.length)}
        onClick={() => void save()}>{text.exportMigration}</Button>
    </div>
    {state === "saved" && <p role="status">{text.migrationSaved}</p>}
    {state === "failed" && <p role="alert" className="text-destructive">{text.migrationFailed}</p>}
  </fieldset>;
}
