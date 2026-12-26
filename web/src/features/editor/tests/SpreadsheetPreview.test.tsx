import { choose } from "@/ui/tests/choose";
import { render, screen } from "@solidjs/testing-library";
import { expect, it, vi } from "vitest";
import { SpreadsheetPreview } from "../SpreadsheetPreview";

vi.mock("@/core/commands", () => ({
  commands: { fsReadBinary: async () => ({ kind: "binary", content: "" }) },
}));
vi.mock("@/features/editor/lib/officeArchive", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  MAX_OFFICE_PREVIEW_BYTES: 100,
  validateOfficeArchive: () => {},
}));
vi.mock("read-excel-file/browser", () => ({
  default: async () => [
    { sheet: "First", data: [["one"]] },
    { sheet: "Second", data: [["two"]] },
  ],
}));

it("shows the worksheet chosen in the dropdown", async () => {
  render(() => <SpreadsheetPreview path="/a.xlsx" size={1} />);
  expect(await screen.findByText("one")).toBeTruthy();
  await choose(
    screen.getByRole("button", { name: "Worksheet First" }),
    "Second",
  );
  expect(await screen.findByText("two")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Worksheet Second" })).toBeTruthy();
});
