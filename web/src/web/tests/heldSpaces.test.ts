// @vitest-environment jsdom
import { createHeldSpaces } from "@/web/tabs";
import { showPane } from "@/web/terminal/hiddenPanes";
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

let visibility: DocumentVisibilityState = "visible";
const cleanup: Array<() => void> = [];
beforeEach(() => {
  vi.useFakeTimers();
  visibility = "visible";
  vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
});
afterEach(() => {
  for (const run of cleanup.splice(0)) run();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function hold(names: string[], limit = 6, silent: string[] = []) {
  const [active, setActive] = createSignal(names[0]!);
  const [spaces, setSpaces] = createSignal(names);
  const [menuOpen, setMenuOpen] = createSignal(false);
  const held = createRoot((dispose) => {
    cleanup.push(dispose);
    return createHeldSpaces({
      spaces,
      active,
      shown: () => "terminal",
      answered: (id) => !silent.includes(id),
      menuOpen,
      limit: () => limit,
    });
  });
  flush();
  const pane = showPane();
  cleanup.push(() => pane.gone());
  /** Lets idle callbacks (a 200 ms timer in jsdom) run. */
  const wait = (ms = 5000) => {
    for (let at = 0; at < ms; at += 100) {
      vi.advanceTimersByTime(100);
      flush();
    }
  };
  const go = (id: string) => {
    setActive(id);
    flush();
  };
  return { held, go, setSpaces, setMenuOpen, pane, wait };
}
const many = Array.from({ length: 20 }, (_, n) => `s${n}`);

it("adds one Space at a time once the shown terminal is drawn, up to the limit", () => {
  const { held, pane, wait } = hold(many);
  wait();
  expect(held()).toEqual([]);
  pane.drawn(true);
  wait(200);
  expect(held()).toEqual(["s0", "s1"]);
  wait();
  expect(held()).toEqual(many.slice(0, 7));
});

it("waits for the answer about one Space before the next", () => {
  const { held, pane, wait } = hold(many, 6, ["s1"]);
  pane.drawn(true);
  wait();
  expect(held()).toEqual(["s0", "s1"]);
});

it("prefers the Spaces shown last and keeps the one that was left", () => {
  const { held, go, pane, wait } = hold(many, 2);
  pane.drawn(true);
  wait();
  go("s9");
  expect(held()).toEqual(["s9", "s0", "s1"]);
  go("s5");
  expect(held()).toEqual(["s5", "s9", "s0"]);
});

it("adds nothing in the background", () => {
  const { held, pane, wait } = hold(many);
  visibility = "hidden";
  document.dispatchEvent(new Event("visibilitychange"));
  pane.drawn(true);
  wait();
  expect(held()).toEqual([]);
  visibility = "visible";
  document.dispatchEvent(new Event("visibilitychange"));
  wait();
  expect(held()).toHaveLength(7);
});

it("drops a lost Space at once", () => {
  const { held, setSpaces, pane, wait } = hold(["a", "b", "c"]);
  pane.drawn(true);
  wait();
  setSpaces(["a", "c"]);
  flush();
  expect(held()).toEqual(["a", "c"]);
});

it("holds all while the Spaces menu is open, even right after a load, and until the choice arrives", () => {
  const { held, go, setMenuOpen, wait } = hold(many);
  setMenuOpen(true);
  flush();
  expect(held()).toEqual(many);
  setMenuOpen(false);
  flush();
  go("s15");
  expect(held()[0]).toBe("s15");
  wait();
  expect(held()).toEqual([]);
});

it("holds nothing for a single Space", () => {
  const { held, pane, wait } = hold(["a"]);
  pane.drawn(true);
  wait();
  expect(held()).toEqual([]);
});
