// §8.3: backdrop, Escape and view selection all close the drawer.
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { createSignal, flush } from "solid-js";

import { RemoteDrawer } from "../RemoteDrawer";

afterEach(cleanup);

function harness() {
  const onClose = vi.fn();
  const onView = vi.fn();
  const [open, setOpen] = createSignal(true);
  const view = render(() => (
    <RemoteDrawer
      agentsEnabled
      open={open()}
      onClose={() => {
        onClose();
        setOpen(false);
      }}
      view="explorer"
      onView={onView}
      changedCount={2}
    >
      <p>Explorer contents</p>
    </RemoteDrawer>
  ));
  return { view, onClose, onView };
}

it("renders a modal dialog with view buttons", () => {
  const { view } = harness();
  const dialog = view.getByRole("dialog", { name: "Sidebar" });
  expect(dialog.getAttribute("aria-modal")).toBe("true");
  expect(view.getByRole("button", { name: "Files" }).getAttribute("aria-pressed")).toBe("true");
  expect(view.getByRole("button", { name: /Git/ }).getAttribute("aria-pressed")).toBe("false");
  expect(view.getByRole("button", { name: "Terminals" })).toBeTruthy();
  expect(view.getByText("Explorer contents")).toBeTruthy();
});

it("keeps the drawer open when selecting Mind maps", () => {
  const { view, onClose, onView } = harness();
  fireEvent.click(view.getByRole("button", { name: "Mind maps" }));
  flush();
  expect(onView).toHaveBeenCalledWith("mind-maps");
  expect(onClose).not.toHaveBeenCalled();
  expect(view.getByRole("dialog")).toBeTruthy();
});

it("closes on a backdrop click", () => {
  const { view, onClose } = harness();
  fireEvent.click(view.getByTestId("remote-drawer-backdrop"));
  flush();
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(view.queryByRole("dialog")).toBeNull();
});

it("closes on Escape", () => {
  const { view, onClose } = harness();
  fireEvent.keyDown(window, { key: "Escape" });
  flush();
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(view.queryByRole("dialog")).toBeNull();
});

it("selecting a view calls onView and closes", () => {
  const { view, onClose, onView } = harness();
  fireEvent.click(view.getByRole("button", { name: /Git/ }));
  flush();
  expect(onView).toHaveBeenCalledWith("source-control");
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(view.queryByRole("dialog")).toBeNull();
});
