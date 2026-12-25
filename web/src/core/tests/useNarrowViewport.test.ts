// §8.3: the narrow/coarse hooks follow matchMedia and clean up.
import { createRoot, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  NARROW_QUERY,
  useCoarsePointer,
  useNarrowViewport,
} from "../useNarrowViewport";

type FakeList = {
  matches: boolean;
  listeners: Set<(e: { matches: boolean }) => void>;
  addEventListener: (type: string, cb: (e: { matches: boolean }) => void) => void;
  removeEventListener: (type: string, cb: (e: { matches: boolean }) => void) => void;
  emit: (matches: boolean) => void;
};

function fakeMedia(initial: Record<string, boolean> = {}) {
  const lists = new Map<string, FakeList>();
  const matchMedia = vi.fn((query: string): FakeList => {
    const listeners = new Set<(e: { matches: boolean }) => void>();
    const list: FakeList = {
      matches: initial[query] ?? false,
      listeners,
      addEventListener: (_type, cb) => {
        listeners.add(cb);
      },
      removeEventListener: (_type, cb) => {
        listeners.delete(cb);
      },
      emit: (matches) => {
        list.matches = matches;
        for (const cb of listeners) cb({ matches });
      },
    };
    lists.set(query, list);
    return list;
  });
  vi.stubGlobal("matchMedia", matchMedia);
  return { matchMedia, lists };
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("useNarrowViewport", () => {
  it("toggles with the mocked matchMedia and removes the listener on cleanup", () => {
    const media = fakeMedia({ [NARROW_QUERY]: false });
    let narrow!: () => boolean;
    let dispose!: () => void;
    createRoot((d) => {
      dispose = d;
      narrow = useNarrowViewport();
    });
    const list = media.lists.get(NARROW_QUERY)!;
    expect(media.matchMedia).toHaveBeenCalledWith(NARROW_QUERY);
    expect(narrow()).toBe(false);
    list.emit(true);
    flush();
    expect(narrow()).toBe(true);
    list.emit(false);
    flush();
    expect(narrow()).toBe(false);
    expect(list.listeners.size).toBe(1);
    dispose();
    expect(list.listeners.size).toBe(0);
  });

  it("coarse pointer uses the pointer: coarse query", () => {
    const media = fakeMedia({ "(pointer: coarse)": true });
    let coarse!: () => boolean;
    let dispose!: () => void;
    createRoot((d) => {
      dispose = d;
      coarse = useCoarsePointer();
    });
    expect(media.matchMedia).toHaveBeenCalledWith("(pointer: coarse)");
    expect(coarse()).toBe(true);
    dispose();
  });

  it("falls back to false without matchMedia", () => {
    vi.stubGlobal("matchMedia", undefined);
    let narrow!: () => boolean;
    let dispose!: () => void;
    createRoot((d) => {
      dispose = d;
      narrow = useNarrowViewport();
    });
    expect(narrow()).toBe(false);
    dispose();
  });
});
