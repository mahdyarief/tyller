// @vitest-environment jsdom
// BC4: quick-key bar visibility follows viewport width (narrow = mobile only),
// not pointer type. Mobile yes; tablet/desktop/desktop-touch no.

import { useNarrowViewport } from "@/core/useNarrowViewport";
import { cleanup } from "@solidjs/testing-library";
import { createRoot } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";

type FakeList = {
  matches: boolean;
  listeners: Set<(e: { matches: boolean }) => void>;
  addEventListener: (_: string, cb: (e: { matches: boolean }) => void) => void;
  removeEventListener: (_: string, cb: (e: { matches: boolean }) => void) => void;
};

function mockMatchMedia(opts: { narrow: boolean; coarse: boolean }) {
  const lists = new Map<string, FakeList>();
  const matchMedia = vi.fn((query: string): FakeList => {
    const listeners = new Set<(e: { matches: boolean }) => void>();
    const matches =
      query.includes("max-width: 767px")
        ? opts.narrow
        : query === "(pointer: coarse)"
          ? opts.coarse
          : false;
    const list: FakeList = {
      matches,
      listeners,
      addEventListener: (_t, cb) => {
        listeners.add(cb);
      },
      removeEventListener: (_t, cb) => {
        listeners.delete(cb);
      },
    };
    lists.set(query, list);
    return list;
  });
  vi.stubGlobal("matchMedia", matchMedia);
  return { matchMedia, lists };
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function narrowFor(opts: { narrow: boolean; coarse: boolean }) {
  mockMatchMedia(opts);
  let narrow!: () => boolean;
  let dispose!: () => void;
  createRoot((d) => {
    dispose = d;
    narrow = useNarrowViewport();
  });
  const value = narrow();
  dispose();
  vi.unstubAllGlobals();
  return value;
}

describe("quick-key bar visibility (BC4)", () => {
  it("mobile (narrow viewport): shown", () => {
    expect(narrowFor({ narrow: true, coarse: true })).toBe(true);
  });

  it("tablet (wide viewport, coarse pointer): not shown", () => {
    expect(narrowFor({ narrow: false, coarse: true })).toBe(false);
  });

  it("desktop (wide viewport, fine pointer): not shown", () => {
    expect(narrowFor({ narrow: false, coarse: false })).toBe(false);
  });

  it("desktop touch screen (wide viewport, coarse pointer): not shown", () => {
    // width decides layout, not pointer type
    expect(narrowFor({ narrow: false, coarse: true })).toBe(false);
  });

  it("App wires typing bar to narrow viewport (not coarse pointer)", async () => {
    // The /app/ terminal passes typingBar={remoteGrant.input && narrow()}.
    // This guards the wiring so a coarse-pointer regression is caught.
    const src = await import("node:fs").then((fs) =>
      fs.readFileSync("web/src/app/AppViews.tsx", "utf8"),
    );
    expect(src).toContain("typingBar={remoteGrant.input && narrow()}");
    expect(src).not.toContain("typingBar={remoteGrant.input && (drawerMode() || coarse())}");
  });
});
