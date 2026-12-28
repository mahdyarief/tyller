// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { historySearch } from "./Search";
import { latestMessages } from "./JumpToLatest";
import { record, reply } from "./fixtures";

afterEach(() => {
  cleanup();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

function mount() {
  let resize!: () => void;
  const observe = vi.fn(), disconnect = vi.fn();
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { resize = callback; }
    observe = observe;
    disconnect = disconnect;
  });
  const input = document.createElement("textarea");
  const log = document.createElement("div");
  log.appendChild(document.createElement("div"));
  document.body.append(input, log);
  const listener = vi.spyOn(log, "addEventListener");
  let height = 1500, viewport = 300;
  Object.defineProperties(log, {
    scrollHeight: { get: () => height },
    clientHeight: { get: () => viewport },
    scrollTop: {
      get: () => top,
      set: (value: number) => { top = Math.min(height - viewport, value); },
    },
  });
  let top = 0;
  log.scrollTo = vi.fn();
  let latest!: ReturnType<typeof latestMessages>;
  let search!: ReturnType<typeof historySearch>;
  render(() => {
    search = historySearch(vi.fn(), () => log);
    latest = latestMessages(() => log, search, () => input);
    return <latest.Jump />;
  });
  flush();
  const scroll = (distance: number) => {
    log.scrollTop = height - viewport - distance;
    fireEvent.scroll(log);
    flush();
  };
  const grow = (size: number, frame = viewport) => {
    height += size;
    viewport = frame;
    resize();
    flush();
  };
  const receive = (r = record(2, "partial", true)) => {
    latest.received(reply().snapshot, reply({ page: { records: [r], nextBefore: null } }).snapshot);
    flush();
  };
  const sent = () => { latest.sent(); flush(); };
  return { input, log, scroll, grow, sent, receive, search, listener, observe, disconnect };
}

const jump = () => screen.queryByRole("button", { name: "Jump to latest" });
const jumpButton = () => screen.getByRole("button", { name: "Jump to latest" });

it("uses one passive listener, preserves the 32 px rule and follows late layout changes", () => {
  const { log, scroll, grow, listener, observe, disconnect } = mount();
  expect(listener.mock.calls.filter(([event]) => event === "scroll")).toEqual([
    ["scroll", expect.any(Function), { passive: true }],
  ]);
  expect(observe).toHaveBeenCalledWith(log);
  expect(observe).toHaveBeenCalledWith(log.firstElementChild);
  expect(log.scrollTop).toBe(1200);
  scroll(32);
  grow(300, 200);
  expect(log.scrollTop).toBe(1600);
  scroll(33);
  grow(10);
  expect(log.scrollTop).toBe(1567);
  expect(jump()).toBeNull();
  grow(50);
  expect(jump()).toBeTruthy();
  cleanup();
  expect(disconnect).toHaveBeenCalledOnce();
});

it("leaves the reader in place, marks only new text and clears at the end", () => {
  const { scroll, receive, log, grow } = mount();
  scroll(100);
  expect(jump()).toBeNull();
  scroll(101);
  expect(jump()).toBeTruthy();
  receive(record(1, "duplicate"));
  receive({ ...record(2, ""), item: { kind: "turn", state: "running", reason: null } });
  expect(screen.queryByText("New messages")).toBeNull();
  receive();
  grow(180);
  expect(log.scrollTop).toBe(1099);
  scroll(50);
  expect(screen.getByText("New messages")).toBeTruthy();
  scroll(0);
  expect(jump()).toBeNull();
  scroll(50);
  receive({ ...record(3, ""), item: { kind: "user", text: "test", fingerprint: "1", images: [] } });
  expect(screen.getByText("New messages")).toBeTruthy();
});

it("follows again when the reader sends a message", () => {
  const { log, scroll, grow, sent, receive } = mount();
  scroll(700);
  sent();
  expect(log.scrollTop).toBe(1200);
  receive(record(2, "mine"));
  grow(200);
  expect(log.scrollTop).toBe(1400);
  expect(jump()).toBeNull();
});

it("smoothly lands at the growing tail and restores keyboard focus", () => {
  const { input, log, grow, scroll } = mount();
  scroll(200);
  fireEvent.click(jumpButton(), { detail: 0 });
  expect(document.activeElement).toBe(input);
  expect(log.scrollTo).toHaveBeenCalledWith({ top: 1200, behavior: "smooth" });
  grow(120);
  scroll(120);
  expect(log.scrollTop).toBe(1320);
  expect(jump()).toBeNull();
  grow(10);
  expect(log.scrollTop).toBe(1330);
});

it.each([[900, false], [180, true]] as const)("jumps %i px immediately without focusing on tap", (distance, reduced) => {
  const { input, log, scroll } = mount();
  vi.stubGlobal("matchMedia", () => ({ matches: reduced }));
  scroll(distance);
  fireEvent.click(jumpButton(), { detail: 1 });
  flush();
  expect(document.activeElement).not.toBe(input);
  expect(log.scrollTo).not.toHaveBeenCalled();
  expect(log.scrollTop).toBe(1200);
  expect(jump()).toBeNull();
});

it("leaves an older result at the end of its own page and returns to live history", async () => {
  const { search, receive, log, grow } = mount();
  search.select({ records: [record(1, "older")], nextBefore: null });
  flush();
  expect(jump()).toBeTruthy();
  receive();
  grow(70);
  expect(log.scrollTop).toBe(1200);
  expect(screen.getByText("New messages")).toBeTruthy();
  fireEvent.click(jumpButton());
  await waitFor(() => expect(search.page()).toBeUndefined());
  expect(log.scrollTop).toBe(1270);
  expect(jump()).toBeNull();
  grow(100);
  expect(log.scrollTop).toBe(1370);
});

it("lets a reader interrupt a smooth jump and stay put during updates", () => {
  const { log, scroll, grow, receive } = mount();
  scroll(200);
  fireEvent.click(jumpButton(), { detail: 1 });
  scroll(140);
  scroll(250);
  receive();
  grow(100);
  scroll(100);
  expect(log.scrollTop).toBe(1200);
  expect(screen.getByText("New messages")).toBeTruthy();
});
