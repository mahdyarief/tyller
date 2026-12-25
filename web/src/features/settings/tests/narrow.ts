import { vi } from "vitest";

/** A page at phone width; undo with `vi.unstubAllGlobals()`. */
export function narrowPage() {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("max-width: 767px"),
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
}
