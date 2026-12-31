import { readFileSync } from "node:fs";
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { MarkdownPreviewPane } from "../MarkdownPreviewPane";
import { LiveMarkdownPreview } from "../MarkdownSourcePreview";

const source = [
  "# A long heading that shares the table column",
  "A paragraph.",
  "",
  "- Check the totals",
  "",
  "| Month | Count |",
  "| --- | --- |",
  "| March | 42 |",
].join("\n");

afterEach(cleanup);

it.each(["file", "split"])(
  "uses a common text and table column in %s",
  async (mode) => {
    const change = vi.fn();
    const props = { source, visible: true, path: "weekly.md" };
    const view = render(() =>
      mode === "file" ? (
        <MarkdownPreviewPane {...props} onSetView={change} />
      ) : (
        <LiveMarkdownPreview {...props} />
      ),
    );
    const table = await view.findByRole("table");
    const column = table.closest(".markdown-file");
    expect(column?.querySelector(":scope > h1")).toBeTruthy();
    expect(column?.querySelector(":scope > p")).toBeTruthy();
    expect(column?.querySelector(":scope > ul")).toBeTruthy();
    expect(
      table.closest(".markdown-table-viewport")?.parentElement?.parentElement,
    ).toBe(column);
    for (const name of ["Copy table", "Download table"]) {
      expect(view.getByRole("button", { name })).toBeTruthy();
    }
    if (mode === "file") {
      const tools = view.container.querySelector(".markdown-file-tools");
      expect(tools?.parentElement).toBe(column?.parentElement);
      expect(tools?.textContent).toContain("Mind map");
      fireEvent.click(view.getByRole("button", { name: "Raw" }));
      expect(change).toHaveBeenCalledWith("raw", expect.any(Number));
    }
  },
);

it("limits the wider layout to file previews and keeps table scrolling local", () => {
  const css = readFileSync(
    `${import.meta.dirname}/../markdown-preview.css`,
    "utf8",
  );
  expect(css).toMatch(
    /\.markdown-file > :is\(h1, [^)]+p, ul, ol, \.markdown-table\)\s*\{[^}]*width: 100%;[^}]*max-width: 64rem/,
  );
  expect(css).toMatch(/\.markdown-table-viewport\s*\{[^}]*overflow: auto/);
  expect(css).toMatch(/\.markdown-file-tools\s*\{[^}]*flex-wrap: wrap/);
});
