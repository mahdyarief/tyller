// @vitest-environment jsdom
import { cleanup, render } from "@solidjs/testing-library";
import { createSignal, For, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { record } from "./fixtures";
import { HistoryRow } from "./HistoryRow";
import { rows } from "./history";
import { latestMessages } from "./JumpToLatest";
import { historySearch } from "./Search";

function release() {
  document.getSelection()?.removeAllRanges();
  document.dispatchEvent(new Event("selectionchange"));
  flush();
}

afterEach(() => {
  cleanup();
  release();
  vi.unstubAllGlobals();
});

const old = "Lab reply complete · QA queue";
const step = "Step 1 of 60. Verify export row 1 and compare monthly totals.";

function stream(height: number) {
  let resize!: () => void;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: () => void) {
        resize = callback;
      }
      observe() {}
      disconnect() {}
    },
  );
  const [delta, setDelta] = createSignal("");
  const history = () =>
    rows([
      { ...record(1, old), turn: "previous" },
      record(2, step + delta(), !delta().endsWith("done")),
    ]);
  const log = document.createElement("div");
  document.body.append(log);
  Object.defineProperties(log, {
    clientHeight: { value: 620 },
    scrollHeight: { get: () => height },
  });
  const view = render(
    () => {
      const search = historySearch(vi.fn(), () => log);
      const latest = latestMessages(
        () => log,
        search,
        () => undefined,
      );
      return (
        <>
          <For each={history()} keyed={(r) => r.seq}>
            {(row) => <HistoryRow row={row()} />}
          </For>
          <latest.Jump />
        </>
      );
    },
    { container: log },
  );
  flush();
  const [previous, current] = log.querySelectorAll("[data-message=reply]");
  Object.defineProperties(current, {
    offsetTop: { value: 300 },
    offsetHeight: { get: () => height - 300 },
  });
  resize();
  flush();
  function select(message: Element, length: number) {
    const anchor = message.querySelector("p")?.firstChild;
    const selection = document.getSelection();
    if (!anchor || !selection) throw Error("Missing reply selection");
    selection.setBaseAndExtent(anchor, 1, anchor, length + 1);
    document.dispatchEvent(new Event("selectionchange"));
    return selection;
  }
  function append(next: string, growth: number) {
    height += growth;
    setDelta(next);
    flush();
    resize();
    flush();
  }
  return { log, select, append, previous, current, view };
}

it.each([
  ["completed", 620, 55, 15],
  ["streaming", 735, 100, 15],
  ["streaming", 2283, 120, 16],
  ["streaming", 2630, 100, 27],
] as const)(
  "keeps a selection in the %s reply at height %i, then resumes following",
  (kind, height, growth, length) => {
    const { log, select, append, previous, current } = stream(height);
    const selected = kind === "completed" ? previous : current;
    const selection = select(selected, length);
    const text = selection.toString();
    expect(text).toHaveLength(length);
    const top = height - 620;
    expect(log.scrollTop).toBe(top);
    append(" more", growth);
    expect(selection.toString()).toBe(text);
    expect(log.scrollTop).toBe(top);
    if (kind === "completed") expect(current.textContent).toContain("more");
    append(" more **done**", 20);
    expect(selection.toString()).toBe(text);
    expect(log.scrollTop).toBe(top);
    release();
    expect(current.querySelector("strong")?.textContent).toBe("done");
    expect(log.scrollTop).toBe(top + growth + 20);
    expect(document.activeElement).toBe(document.body);
  },
);

it("preserves the reader's place after a manual scroll while selecting", () => {
  const { log, previous, select, append, view } = stream(2283);
  const text = previous.querySelector("p");
  select(previous, 15);
  log.scrollTop = 1460;
  log.dispatchEvent(new Event("scroll"));
  append(" done", 200);
  expect(previous.querySelector("p")).toBe(text);
  release();
  expect(log.scrollTop).toBe(1460);
  expect(view.getByRole("button", { name: "Jump to latest" })).toBeTruthy();
});

it("keeps a backward selection through 60 deltas and renders only the latest text on release", () => {
  const { log, current, previous, select, append } = stream(735);
  const first = previous.querySelector("p");
  const selection = select(current, 16);
  const anchor = selection.anchorNode;
  if (!anchor) throw Error("Missing anchor");
  selection.setBaseAndExtent(anchor, 20, anchor, 4);
  const selected = selection.toString();
  const render = vi.spyOn(
    current.firstElementChild ?? current,
    "replaceChildren",
  );
  for (let i = 1; i <= 60; i++) {
    append(` Step ${i} of 60`, 10);
    document.dispatchEvent(new Event("selectionchange"));
    expect(selection.toString()).toBe(selected);
    expect(log.scrollTop).toBe(115);
  }
  expect(previous.querySelector("p")).toBe(first);
  expect(render).not.toHaveBeenCalled();
  release();
  expect(render).toHaveBeenCalledTimes(1);
  expect(current.textContent).toContain("Step 60 of 60");
  expect(log.scrollTop).toBe(715);
});

it("discards pending paints and scroll work when leaving a chat", () => {
  const prior = stream(735);
  prior.select(prior.current, 15);
  prior.append(" old chat", 200);
  const paint = vi.spyOn(
    prior.current.firstElementChild ?? prior.current,
    "replaceChildren",
  );
  prior.view.unmount();
  const other = stream(620);
  other.append(" other chat", 45);
  expect(other.current.textContent).toContain("other chat");
  expect(other.log.scrollTop).toBe(45);
  release();
  expect(paint).not.toHaveBeenCalled();
  expect(prior.log.scrollTop).toBe(115);
  expect(other.log.textContent).not.toContain("old chat");
});
