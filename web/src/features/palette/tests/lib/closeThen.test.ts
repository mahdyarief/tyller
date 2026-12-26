import { afterEach, describe, expect, it, vi } from "vitest";
import { closeThen } from "../../lib/closeThen";

afterEach(() => {
  vi.useRealTimers();
});

describe("closeThen", () => {
  it("dismisses synchronously and runs the callback after a macrotask", () => {
    vi.useFakeTimers();
    const order: string[] = [];
    closeThen(
      () => order.push("dismiss"),
      () => order.push("after"),
    );

    expect(order).toEqual(["dismiss"]);
    vi.runAllTimers();
    expect(order).toEqual(["dismiss", "after"]);
  });
});
