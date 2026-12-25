import { render, fireEvent } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import { OnThisPage } from "../OnThisPage";

const headings = [
  { id: "h1", text: "One", level: 1, line: 1 },
  { id: "h2", text: "Two", level: 2, line: 2 },
  { id: "h3", text: "Three", level: 3, line: 3 },
];

describe("OnThisPage", () => {
  it("opens outline options menu with level and actions", async () => {
    const onHide = vi.fn();
    const { getByTitle, getByRole, findByRole } = render(() => (
      <OnThisPage headings={headings} onNavigate={vi.fn()} onHide={onHide} />
    ));

    fireEvent.click(getByTitle("Outline options"));
    const menu = await findByRole("menu");
    expect(menu).toBeTruthy();
    expect(getByRole("menuitemradio", { name: "H1" })).toBeTruthy();
    expect(getByRole("menuitemradio", { name: "H1–H3" })).toBeTruthy();
    expect(getByRole("menuitem", { name: "Collapse all" })).toBeTruthy();
    expect(getByRole("menuitem", { name: "Expand all" })).toBeTruthy();

    fireEvent.click(getByRole("menuitem", { name: "Hide outline" }));
    expect(onHide).toHaveBeenCalled();
  });

  it("collapse all and expand all buttons exist", async () => {
    const { getByTitle, findByRole, getByRole } = render(() => (
      <OnThisPage headings={headings} onNavigate={vi.fn()} />
    ));
    fireEvent.click(getByTitle("Outline options"));
    await findByRole("menu");
    expect(getByRole("menuitem", { name: "Collapse all" })).toBeTruthy();
    expect(getByRole("menuitem", { name: "Expand all" })).toBeTruthy();
  });
});
