import { afterEach, describe, expect, it, vi } from "vitest";
import {
  openUrlInPreview,
  setPreviewNavigator,
} from "../lib/navigator";

afterEach(() => setPreviewNavigator(null));

describe("openUrlInPreview", () => {
  it("returns false without a navigator", () => {
    expect(openUrlInPreview("https://example.com")).toBe(false);
  });

  it("delegates to the registered navigator", () => {
    const openUrl = vi.fn(() => true);
    setPreviewNavigator({ openUrl });
    expect(openUrlInPreview("https://example.com/a?b=1")).toBe(true);
    expect(openUrl).toHaveBeenCalledWith("https://example.com/a?b=1");
  });

  it("returns false when the navigator refuses", () => {
    setPreviewNavigator({ openUrl: () => false });
    expect(openUrlInPreview("javascript:alert(1)")).toBe(false);
  });

  it("swallows navigator errors and returns false", () => {
    setPreviewNavigator({
      openUrl: () => {
        throw new Error("boom");
      },
    });
    expect(openUrlInPreview("https://example.com")).toBe(false);
  });

  it("stops delegating after the navigator is cleared", () => {
    setPreviewNavigator({ openUrl: () => true });
    setPreviewNavigator(null);
    expect(openUrlInPreview("https://example.com")).toBe(false);
  });
});
