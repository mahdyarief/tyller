import { cleanup, fireEvent } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("@/features/markdown/lib/pngClipboard", () => ({
  downloadText: vi.fn(),
  downloadBlob: vi.fn(),
  writePngClipboard: vi.fn().mockRejectedValue(new Error("no clipboard")),
}));
vi.mock("@/features/markdown/lib/tableImageDraw", () => ({
  drawTableToPngBlob: vi.fn().mockResolvedValue(new Blob(["png"], { type: "image/png" })),
}));

vi.mock("@/features/markdown/markdownDownloads", () => ({ downloadBlob: vi.fn(), downloadImage: vi.fn() }));

import { downloadText } from "@/features/markdown/lib/pngClipboard";
import { downloadBlob } from "@/features/markdown/markdownDownloads";
import { wrapMarkdownTable } from "@/features/markdown/markdownTable";

afterEach(() => cleanup());

function makeTable() {
  const table = document.createElement("table");
  const row = document.createElement("tr");
  const cell = document.createElement("td");
  cell.textContent = "x";
  row.append(cell);
  table.append(row);
  return table;
}

it("CSV download is prefixed with a BOM", async () => {
  const table = makeTable();
  const ac = new AbortController();
  const wrapper = wrapMarkdownTable(table, ac.signal, "/doc.md", 1);
  document.body.append(wrapper);

  const downloadTrigger = Array.from(wrapper.querySelectorAll("button")).find(
    (b) => b.getAttribute("aria-label") === "Download table",
  )!;
  fireEvent.click(downloadTrigger);
  const csvOption = Array.from(wrapper.querySelectorAll("button")).find(
    (b) => b.getAttribute("title") === "Download table as CSV",
  )!;
  fireEvent.click(csvOption);

  await vi.waitFor(() => expect(downloadText).toHaveBeenCalled());
  const [text] = (downloadText as any).mock.calls[0];
  expect(text.startsWith("\uFEFF")).toBe(true);
  expect(text).toContain("x");

  ac.abort();
  wrapper.remove();
});

it("falls back to downloading PNG when clipboard copy fails", async () => {
  const table = makeTable();
  const ac = new AbortController();
  const wrapper = wrapMarkdownTable(table, ac.signal, "/doc.md", 1);
  document.body.append(wrapper);

  const copyTrigger = Array.from(wrapper.querySelectorAll("button")).find(
    (b) => b.getAttribute("aria-label") === "Copy table",
  )!;
  fireEvent.click(copyTrigger);
  const pngOption = Array.from(wrapper.querySelectorAll("button")).find(
    (b) => b.getAttribute("title") === "Copy table as PNG",
  )!;
  fireEvent.click(pngOption);

  await vi.waitFor(() => expect(downloadBlob).toHaveBeenCalled());
  ac.abort();
  wrapper.remove();
});
