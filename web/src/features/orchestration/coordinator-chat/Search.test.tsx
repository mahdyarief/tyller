// @vitest-environment jsdom
import { fireEvent, render, screen } from "@solidjs/testing-library";
import { expect, it, vi } from "vitest";
import { record } from "./fixtures";
import { historySearch } from "./Search";

it("cancels stale scans, opens the exact message and returns to latest", async () => {
  let finish!: (value: unknown) => void;
  const late = new Promise(resolve => { finish = resolve; });
  const request = vi.fn().mockReturnValueOnce(late)
    .mockResolvedValueOnce({ kind: "search", hits: [], before: 30 })
    .mockResolvedValueOnce({ kind: "search", before: null, hits: [
      { seq: 8, who: "Worker", timestampMs: 1000, snippet: "Laporan selesai" },
    ] })
    .mockResolvedValueOnce({ kind: "page", page: { records: [record(8, "selected")], nextBefore: 8 } });
  render(() => {
    const search = historySearch(request, vi.fn());
    return <><search.Toggle /><search.Panel />{search.page()?.records[0]?.seq ?? "live"}</>;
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
