import { afterEach, describe, expect, it, vi } from "vitest";
import { isTerminalSurfaceTarget, leafAt } from "../terminalSurfaceTarget";

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("isTerminalSurfaceTarget", () => {
  it("recognizes terminal surface descendants", () => {
    const terminalTarget = {
      closest: vi.fn(() => ({ terminal: true }) as unknown as Element),
    } as unknown as EventTarget;
    const regularTarget = {
      closest: vi.fn(() => null),
    } as unknown as EventTarget;

    expect(isTerminalSurfaceTarget(terminalTarget)).toBe(true);
    expect(isTerminalSurfaceTarget(regularTarget)).toBe(false);
    expect(isTerminalSurfaceTarget(null)).toBe(false);
  });
});

describe("leafAt", () => {
  it("returns the integer leaf id under the point or null", () => {
    const elementFromPoint = vi.fn((x: number) =>
      x === 10
        ? {
            closest: () => ({ dataset: { terminalDropLeaf: "42" } }),
          }
        : x === 20
          ? {
              closest: () => ({ dataset: { terminalDropLeaf: "1.5" } }),
            }
          : null,
    );
    vi.stubGlobal("document", { elementFromPoint });

    expect(leafAt(10, 0)).toBe(42);
    expect(leafAt(20, 0)).toBeNull();
    expect(leafAt(30, 0)).toBeNull();
  });
});
