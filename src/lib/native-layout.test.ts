/** @vitest-environment jsdom */
import { afterEach, expect, it } from "vitest";
import fixture from "../../tests/integration/gpui-layout.json";
import { LAYOUT_STORAGE_KEY } from "./dock-layout";
import { savedNativeLayout } from "./native-layout";
import { nativeMigrationJson } from "./native-migration";

const panels = Object.fromEntries(Object.entries({
  files: "explorer", start: "welcome", query1: "sql-editor", query2: "remote-query",
  rows: "results", schema: "schema-compare", table: "data-result",
}).map(([id, contentComponent]) => [id, {
  id, contentComponent, title: "private title", params: { sql: "private SQL", connectionId: "private id" },
}]));

function group(size: number, views: string[], activeView = views[0]) {
  return { type: "leaf", size, data: { views, id: "group-" + views[0], activeView } };
}
function branch(size: number, ...data: unknown[]) {
  return { type: "branch", size, data };
}
function store(root: unknown, orientation = "HORIZONTAL") {
  const layout = { grid: { root, orientation }, panels, activeGroup: "group-query2" };
  const data = JSON.stringify({ version: 1, layout });
  localStorage.setItem(LAYOUT_STORAGE_KEY, data);
  return data;
}
afterEach(() => localStorage.clear());

it("includes only the native tree from a saved Dockview layout, and only on opt-in", async () => {
  const source = store(branch(900, group(300, ["files"]), group(700, ["start", "query1", "rows"], "query1")));
  const selection = { preferences: null, sqlite: [], remote: [], snippets: [] };
  expect(JSON.parse(await nativeMigrationJson(selection))).not.toHaveProperty("layout");
  const data = await nativeMigrationJson({ ...selection, includeLayout: true });
  expect(JSON.parse(data).layout).toEqual(fixture);
  expect(data).not.toContain("private");
  expect(localStorage.getItem(LAYOUT_STORAGE_KEY)).toBe(source);
  localStorage.removeItem(LAYOUT_STORAGE_KEY);
  await expect(nativeMigrationJson({ ...selection, includeLayout: true })).rejects.toThrow();
});

const pane = (name: string) => ({ Group: { tabs: [name], active: name } });
it("uses the active query group, alternating axes and sizes after pruning other panels", () => {
  store(branch(900,
    group(200, ["files"]), group(300, ["query1"]), group(80, ["schema"]),
    branch(600, group(150, ["rows"]), group(450, ["query2"])),
  ));
  expect(savedNativeLayout()?.root).toEqual({ Split: {
    horizontal: true, ratio: 0.25, children: [pane("Explorer"), {
      Split: { horizontal: false, ratio: 0.25, children: [pane("Results"), pane("Sql")] },
    }],
  } });
});

it("retains tab order and visibility and converts three-way splits with bounded ratios", () => {
  store(branch(900, group(900, ["rows", "files", "start"], "files")));
  expect(savedNativeLayout()?.root).toEqual({ Group: { tabs: ["Results", "Explorer", "Sql"], active: "Explorer" } });
  store(branch(900, group(1, ["start"]), group(100, ["files"]), group(100, ["table"])), "VERTICAL");
  expect(savedNativeLayout()?.root).toEqual({ Split: {
    horizontal: false, ratio: 0.08, children: [pane("Sql"), {
      Split: { horizontal: false, ratio: 0.5, children: [pane("Explorer"), pane("Results")] },
    }],
  } });
});

it("disables incomplete, duplicate, unknown or corrupt layouts without changing storage", () => {
  for (const root of [
    branch(800, group(800, ["files", "rows"])),
    branch(800, group(800, ["files", "rows", "query1", "missing"])),
    branch(800, group(800, ["files", "rows", "query1", "files"])),
    branch(800, group(800, ["files", "rows"]), { ...group(220, ["start"]), visible: false }),
    { type: "unknown" },
  ]) {
    const before = store(root);
    expect(savedNativeLayout()).toBeUndefined();
    expect(localStorage.getItem(LAYOUT_STORAGE_KEY)).toBe(before);
  }
  localStorage.setItem(LAYOUT_STORAGE_KEY, "{");
  expect(savedNativeLayout()).toBeUndefined();
  expect(localStorage.getItem(LAYOUT_STORAGE_KEY)).toBe("{");
});
