/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ThemeProvider } from "@/components/theme-provider";
import { saveWorkbenchFile } from "@/services/workbench-files";
import { saveSqlSnippet } from "@/stores/sql-snippets";
import { NativeMigrationExport } from "./NativeMigrationExport";

vi.mock("@/services/workbench-files", () => ({ saveWorkbenchFile: vi.fn() }));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("exports only resolved preferences by default and requires explicit opt-in for saved SQL", async () => {
  vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener() {}, removeEventListener() {} }));
  saveSqlSnippet("Example", "SELECT 7");
  const save = vi.mocked(saveWorkbenchFile).mockResolvedValueOnce(true).mockRejectedValueOnce(new Error("private details"));
  render(<ThemeProvider><NativeMigrationExport /></ThemeProvider>);
  const button = screen.getByRole("button", { name: "导出 JSON" });
  expect(save).not.toHaveBeenCalled();
  fireEvent.click(button);
  await screen.findByRole("status");
  expect(save.mock.calls[0][0]).toBe("migration");
  expect(JSON.parse(save.mock.calls[0][1])).toEqual({
    format: "anovadbstudio-webview", version: 1, profiles: [], snippets: [],
    preferences: { theme: "dark", language: "zh-CN", history: "session", commandShortcut: "shift-p" },
  });
  fireEvent.click(screen.getByRole("checkbox", { name: /SQL 片段/ }));
  fireEvent.click(button);
  await waitFor(() => expect(save).toHaveBeenCalledTimes(2));
  expect(JSON.parse(save.mock.calls[1][1]).snippets).toEqual([{ name: "Example", sql: "SELECT 7", favorite: false }]);
  expect((await screen.findByRole("alert")).textContent).not.toContain("private details");
});
