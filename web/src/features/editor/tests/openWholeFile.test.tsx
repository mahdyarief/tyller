import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { CsvHeadPreview } from "../CsvHeadPreview";
import { CsvPreview } from "../CsvPreview";
import { TextHeadPreview } from "../TextHeadPreview";

vi.mock("@/core/commands", () => ({
  commands: {
    fsReadHead: vi.fn().mockResolvedValue({
      content: "a,b\n1,2\n",
      truncated: true,
      size: 8,
      nextOffset: 8,
    }),
  },
}));

afterEach(cleanup);

it("opens a CSV as text", async () => {
  const open = vi.fn();
  render(() => <CsvPreview content={"a,b\n1,2\n"} delimiter="," onEdit={open} />);
  fireEvent.click(await screen.findByRole("button", { name: "Edit as text" }));
  expect(open).toHaveBeenCalledOnce();
});

it("opens the whole of a large CSV as text", async () => {
  const open = vi.fn();
  render(() => (
    <CsvHeadPreview path="/w/a.csv" sizeLabel="9 MB" onOpenAnyway={open} />
  ));
  fireEvent.click(
    await screen.findByRole("button", { name: "Open whole file as text" }),
  );
  expect(open).toHaveBeenCalledOnce();
});

it("opens the whole of a large text file", async () => {
  const open = vi.fn();
  render(() => (
    <TextHeadPreview path="/w/a.log" sizeLabel="9 MB" onOpenAnyway={open} />
  ));
  fireEvent.click(await screen.findByRole("button", { name: "Open anyway" }));
  expect(open).toHaveBeenCalledOnce();
});
