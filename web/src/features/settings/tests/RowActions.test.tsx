import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { RowActions } from "../RowActions";

vi.mock("@/core/useNarrowViewport", () => ({
  useNarrowViewport: () => () => true,
}));
afterEach(cleanup);

it("keeps a line between the delete entry and the one above it", async () => {
  render(() => (
    <RowActions
      label="one"
      actions={[{ label: "Edit" }, { label: "Delete", destructive: true }]}
    />
  ));
  fireEvent.click(screen.getByRole("button", { name: "More for one" }));
  const remove = await screen.findByRole("menuitem", { name: "Delete" });
  const line = remove.previousElementSibling;
  expect(line?.tagName).toBe("HR");
  expect(line?.previousElementSibling?.textContent).toBe("Edit");
});
