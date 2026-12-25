import { fireEvent, render, waitFor } from "@solidjs/testing-library";
import { expect, it } from "vitest";
import { LiveMarkdownPreview } from "../MarkdownSourcePreview";

it("shows the outline as a column beside the text, and hides and shows it", async () => {
  localStorage.clear();
  const source = "# One\n\ntext\n\n## Two\n\ntext\n";
  const { findByRole, getByTitle, queryByRole } = render(() => (
    <LiveMarkdownPreview path="/a.md" visible source={source} />
  ));
  const outline = await findByRole("navigation", { name: "Document outline" });
  expect([...outline.querySelectorAll("[role=treeitem]")].map((e) => e.textContent)).toEqual(["One", "Two"]);
  // A column of the pane: not a row above the text.
  expect(outline.parentElement?.className).not.toContain("flex-col");
  expect(outline.parentElement?.querySelector(".markdown-body")?.closest("[role=navigation]")).toBeNull();

  fireEvent.click(getByTitle("Hide outline"));
  await waitFor(() => expect(queryByRole("navigation")).toBeNull());
  fireEvent.click(getByTitle("Show outline"));
  await findByRole("navigation", { name: "Document outline" });
});
