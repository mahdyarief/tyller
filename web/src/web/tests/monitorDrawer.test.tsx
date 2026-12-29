// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { normalizeDevice } from "../api";
import RemoteApp from "../RemoteApp";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("opens the tabs drawer on the first click and closes it on the second", () => {
  vi.stubGlobal(
    "EventSource",
    class {
      addEventListener() {}
      close() {}
    },
  );
  const device = normalizeDevice({ id: "d1", name: "phone", grant: {} });
  const view = render(() => <RemoteApp device={device} />);
  const button = view.getByRole("button", { name: "Show tabs" });
  const backdrop = () => view.queryByRole("button", { name: "Close tabs" });
  const shows = (open: boolean) => {
    flush();
    expect(backdrop() !== null).toBe(open);
    expect(button.getAttribute("aria-expanded")).toBe(String(open));
  };
  shows(false);
  for (const open of [true, false, true]) {
    fireEvent.click(button);
    shows(open);
  }
  // Closed another way, the next click opens it again.
  fireEvent.click(backdrop()!);
  shows(false);
  fireEvent.click(button);
  shows(true);
});
