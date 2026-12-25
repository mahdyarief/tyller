import { fireEvent, screen } from "@solidjs/testing-library";
import { vi } from "vitest";

/** Opens a `Select` by its button and takes an option with the keyboard. */
export async function choose(trigger: HTMLElement, option: string) {
  fireEvent.click(trigger);
  const item = await screen.findByRole("option", { name: option });
  item.focus();
  fireEvent.keyDown(item, { key: "Enter" });
  await vi.waitFor(() => {
    if (screen.queryByRole("listbox")) throw new Error("the list is open");
  });
}
