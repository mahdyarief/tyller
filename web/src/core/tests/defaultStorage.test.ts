import { afterEach, describe, expect, it } from "vitest";
import { defaultStorage } from "../defaultStorage";

const originalLocalStorage = Object.getOwnPropertyDescriptor(
  globalThis,
  "localStorage",
);

afterEach(() => {
  if (originalLocalStorage) {
    Object.defineProperty(globalThis, "localStorage", originalLocalStorage);
  }
});

describe("defaultStorage", () => {
  it("returns localStorage when accessible", () => {
    expect(defaultStorage()).toBe(globalThis.localStorage);
  });

  it("returns null when accessing localStorage throws", () => {
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      get() {
        throw new DOMException("blocked", "SecurityError");
      },
    });
    expect(defaultStorage()).toBeNull();
  });
});
