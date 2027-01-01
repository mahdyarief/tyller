// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { record } from "./fixtures";
import { historySearch } from "./Search";

afterEach(cleanup);

it("cancels stale scans, opens the exact message and returns to latest", async () => {
  let finish!: (value: unknown) => void;
  const late = new Promise((resolve) => {
    finish = resolve;
  });
  const request = vi
    .fn()
    .mockReturnValueOnce(late)
    .mockResolvedValueOnce({ kind: "search", hits: [], before: 30 })
    .mockResolvedValueOnce({
      kind: "search",
      before: null,
      hits: [
        {
          seq: 8,
          who: "Worker",
          timestampMs: 1000,
          snippet: "Laporan selesai",
        },
      ],
    })
    .mockResolvedValueOnce({
      kind: "page",
      page: { records: [record(8, "selected")], nextBefore: 8 },
    });
  render(() => {
    const search = historySearch(request, vi.fn());
    return (
      <>
        <search.Toggle />
        <search.Panel />
        {search.page()?.records[0]?.seq ?? "live"}
      </>
    );
  });
  fireEvent.click(screen.getByRole("button", { name: "Search" }));
  const field = await screen.findByRole("searchbox");
  fireEvent.input(field, { target: { value: "stale" } });
  await vi.waitFor(() => expect(request).toHaveBeenCalledTimes(1));
  fireEvent.input(field, { target: { value: "selesai" } });
  finish({ kind: "search", before: 99, hits: [] });
  fireEvent.click(await screen.findByText("Laporan selesai"));
  await screen.findByText("Latest");
  expect(request).toHaveBeenCalledTimes(4);
  expect(request).toHaveBeenLastCalledWith({ kind: "page", before: 9 });
  fireEvent.click(screen.getByText("Latest"));
  await screen.findByText("live");
});

it("keeps Clear and each touch result in separate 44px targets", async () => {
  const request = vi.fn().mockResolvedValue({
    kind: "search",
    before: null,
    hits: [8, 7].map((seq) => ({
      seq,
      who: "Coordinator",
      timestampMs: 1000,
      snippet: `Verify export order ${seq}`,
    })),
  });
  render(() => {
    const search = historySearch(request, vi.fn());
    return (
      <>
        <search.Toggle />
        <search.Panel />
      </>
    );
  });
  fireEvent.click(screen.getByRole("button", { name: "Search" }));
  const field = await screen.findByRole<HTMLInputElement>("searchbox");
  fireEvent.input(field, { target: { value: "Verify export order" } });
  const results = await screen.findAllByRole("button", {
    name: /Verify export order/,
  });
  const clear = screen.getByRole("button", { name: "Clear search" });
  expect(results).toHaveLength(2);
  expect(clear.matches(".chat-search > div > button")).toBe(true);
  expect(field.matches(".chat-search > div > input")).toBe(true);
  expect(results.every((row) => row.matches(".chat-search > button"))).toBe(
    true,
  );
  // jsdom has no hit testing. Check the phone/coarse rules on the actual widget structure.
  const css = readFileSync(join(__dirname, "conversation-log.css"), "utf8");
  const touch = css.split("@media (pointer: coarse), (width < 40rem)")[1];
  expect(touch).toBeDefined();
  expect(touch).toMatch(/\.chat-search > div\s*\{[^}]*display: flex/);
  expect(touch).toMatch(
    /\.chat-search :is\(input, button\)\s*\{[^}]*min-width: 44px;[^}]*min-height: 44px/,
  );
  expect(touch).toMatch(
    /\.chat-search > div > button\s*\{[^}]*position: static/,
  );
  expect(touch).toMatch(
    /\.chat-search > div > button::after\s*\{[^}]*content: none/,
  );
  fireEvent.click(clear);
  await vi.waitFor(() => expect(field.value).toBe(""));
  expect(document.activeElement).toBe(field);
  expect(
    screen.queryByRole("button", { name: /Verify export order/ }),
  ).toBeNull();
  expect(screen.getByRole("status").textContent).toBe("");
  expect(request).toHaveBeenCalledTimes(1);
  fireEvent.input(field, { target: { value: "next" } });
  await screen.findByRole("button", { name: "Clear search" });
  fireEvent.keyDown(field, { key: "Escape" });
  await vi.waitFor(() => expect(field.value).toBe(""));
  expect(document.activeElement).toBe(field);
  fireEvent.keyDown(field, { key: "Escape" });
  await vi.waitFor(() => expect(screen.queryByRole("searchbox")).toBeNull());
});
