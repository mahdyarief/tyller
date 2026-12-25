import { describe, expect, it } from "vitest";
import {
  formatHeadSize,
  headSummary,
  TEXT_HEAD_BYTES,
} from "../TextHeadPreview";

describe("formatHeadSize", () => {
  it("formats bytes, kilobytes, and megabytes", () => {
    expect(formatHeadSize(0)).toBe("0 B");
    expect(formatHeadSize(512)).toBe("512 B");
    expect(formatHeadSize(1024)).toBe("1 KB");
    expect(formatHeadSize(256 * 1024)).toBe("256 KB");
    expect(formatHeadSize(1536 * 1024)).toBe("1.5 MB");
  });
});

describe("headSummary", () => {
  it("says how much of a truncated file is shown", () => {
    expect(headSummary(TEXT_HEAD_BYTES, "2.4 MB", true)).toBe(
      "Showing the first 256 KB of 2.4 MB · read-only",
    );
  });

  it("names a fully shown file without a first-bytes prefix", () => {
    expect(headSummary(1200, "1.2 KB", false)).toBe("1.2 KB · read-only");
  });
});
