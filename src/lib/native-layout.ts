import { LAYOUT_STORAGE_KEY } from "./dock-layout";
import { isRecord } from "@/services/result-values";

type Pane = "Explorer" | "Sql" | "Results";
type Node =
  | { Group: { tabs: Pane[]; active: Pane } }
  | { Split: { horizontal: boolean; ratio: number; children: [Node, Node] } };
interface Layout { root: Node; floating: null }
interface Tab { pane: Pane; score: number; active: boolean }
interface Section { size: number; project: () => Node | undefined }

// Dockview 8 serializes the root orientation once. Each descendant branch
// alternates axes and each child's size is measured along its parent's axis.
// Preserve only the three native pane positions, never a saved panel object.
export function savedNativeLayout(): Layout | undefined {
  try {
    const raw = localStorage.getItem(LAYOUT_STORAGE_KEY);
    if (!raw || raw.length > 1024 * 1024) return;
    const saved: unknown = JSON.parse(raw);
    if (!isRecord(saved) || saved.version !== 1 || !isRecord(saved.layout)) return;
    const { grid, panels, activeGroup } = saved.layout;
    if (!isRecord(grid) || !isRecord(panels) ||
      (grid.orientation !== "HORIZONTAL" && grid.orientation !== "VERTICAL")) return;

    const winners = new Map<Pane, Tab>();
    const seen = new Set<string>();
    let budget = 512;
    function visit(node: unknown, horizontal: boolean, depth: number): Section {
      if (!isRecord(node) || depth > 16 || --budget < 0 ||
        node.visible !== undefined && typeof node.visible !== "boolean") throw new Error("Invalid grid");
      const size = node.size ?? 1;
      if (typeof size !== "number" || !Number.isFinite(size) || size < 0 || size > 1_000_000) {
        throw new Error("Invalid grid size");
      }
      if (node.visible === false) return { size, project: () => undefined };
      const data = node.data;
      if (node.type === "branch" && Array.isArray(data)) {
        const children = data.map(child => visit(child, !horizontal, depth + 1));
        return { size, project: () => {
          // Reduce an n-way split to binary splits, dropping unrelated tools.
          let next: Node | undefined;
          let total = 0;
          for (const child of children.toReversed()) {
            const current = child.project();
            if (!current) continue;
            total += child.size;
            const ratio = Math.min(0.92, Math.max(0.08, total ? child.size / total : 0.5));
            next = next ? { Split: { horizontal, ratio, children: [current, next] } } : current;
          }
          return next;
        } };
      }
      if (node.type !== "leaf" || !isRecord(data) || !Array.isArray(data.views) ||
        typeof data.id !== "string" || !isRecord(panels)) throw new Error("Invalid group");
      const tabs: Tab[] = [];
      for (const id of data.views) {
        if (typeof id !== "string" || --budget < 0 || seen.has(id) || !Object.hasOwn(panels, id)) {
          throw new Error("Invalid panel");
        }
        seen.add(id);
        const panel = panels[id];
        if (!isRecord(panel) || panel.id !== id) throw new Error("Invalid panel");
        const kind = panel.contentComponent;
        let pane: Pane;
        if (kind === "explorer") pane = "Explorer";
        else if (kind === "sql-editor" || kind === "remote-query" || kind === "welcome") pane = "Sql";
        else if (kind === "results" || kind === "data-result" || kind === "remote-table") pane = "Results";
        else continue;
        const active = id === data.activeView;
        const fallback = kind === "welcome" || kind === "data-result" || kind === "remote-table";
        const score = (fallback ? 0 : 4) + (active ? 2 : 0) + (activeGroup === data.id ? 1 : 0);
        const tab = { pane, score, active };
        tabs.push(tab);
        if (score > (winners.get(pane)?.score ?? -1)) winners.set(pane, tab);
      }
      return { size, project: () => {
        const kept = tabs.filter(tab => winners.get(tab.pane) === tab);
        if (!kept.length) return;
        const active = kept.find(tab => tab.active) ?? kept[0];
        return { Group: { tabs: kept.map(tab => tab.pane), active: active.pane } };
      } };
    }
    const root = visit(grid.root, grid.orientation === "HORIZONTAL", 0).project();
    if (root && winners.size === 3) return { root, floating: null };
  } catch {
    // Unlike ordinary layout recovery, migration never repairs or clears storage.
    return;
  }
}
