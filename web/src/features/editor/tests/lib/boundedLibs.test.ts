import { describe, expect, it } from "vitest";
import { parseDelimitedPreview } from "@/features/editor/lib/csvPreview";
import { saveFailure } from "@/features/editor/lib/saveFailure";
import {
  base64ToArrayBuffer,
  validateOfficeArchive,
} from "@/features/editor/lib/officeArchive";
import { buildPreviewSheets, MAX_SHEETS } from "@/features/editor/lib/spreadsheetPreview";

describe("csvPreview bounds", () => {
  it("caps rows and columns", () => {
    const input = Array.from({ length: 300 }, (_, r) =>
      Array.from({ length: 50 }, (_, c) => `r${r}c${c}`).join(","),
    ).join("\n");
    const preview = parseDelimitedPreview(input);
    expect(preview.rows.length).toBe(201);
    expect(preview.columns).toBe(40);
    expect(preview.truncated).toBe(true);
  });
  it("respects quoting", () => {
    expect(parseDelimitedPreview('a,"b,c"\n1,2').rows[0]).toEqual(["a", "b,c"]);
  });
});

describe("saveFailure", () => {
  it("names the disconnected host and keeps the draft promise", () => {
    expect(saveFailure(new Error("not connected to devbox"))).toContain("devbox");
    expect(saveFailure(new Error("disk full"))).toBe("disk full");
  });
});

describe("officeArchive guard", () => {
  it("rejects non-ZIP bytes", () => {
    expect(() => validateOfficeArchive(new ArrayBuffer(4), "DOCX")).toThrow();
  });

  it("decodes base64 strings into raw bytes", () => {
    const bytes = new Uint8Array(base64ToArrayBuffer("AQID"));
    expect(Array.from(bytes)).toEqual([1, 2, 3]);
  });
});

describe("spreadsheetPreview bounds", () => {
  it("caps sheets", () => {
    const workbook = Array.from({ length: MAX_SHEETS + 5 }, (_, i) => ({
      sheet: `S${i}`,
      data: [["a"]],
    }));
    const result = buildPreviewSheets(workbook);
    expect(result.sheets.length).toBe(MAX_SHEETS);
    expect(result.truncated).toBe(true);
  });
});
