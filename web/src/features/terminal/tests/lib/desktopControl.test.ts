import { InputDeclined } from "@/core/terminalControl";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { BoundedPtyWriter } from "../../lib/BoundedPtyWriter";
import { desktopFit, desktopInput, forgetGrid } from "../../lib/desktopControl";
import {
  desktopViewer,
  viewerBounds,
  watchDesktopControl,
} from "../../lib/desktopViewer";

const events = vi.hoisted(() => ({
  receive: (_: { payload: number[] }) => {},
}));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_name: string, receive: typeof events.receive) => {
    events.receive = receive;
    return vi.fn();
  },
}));

afterEach(() => {
  forgetGrid(17);
  flush();
});

it("tracks the controller's grid and refits the desktop once on hand-back", async () => {
  const stop = watchDesktopControl();
  const fit = vi.fn(async () => {});
  await desktopFit(17, fit, [8, 16]);
  await desktopInput(17, async () => {});
  fit.mockClear();
  events.receive({ payload: [17, 42, 30] });
  flush();
  expect(desktopViewer(17)).toBe(true);
  expect(viewerBounds(17)).toEqual({ width: "350px", height: "480px" });
  expect(fit).not.toHaveBeenCalled();
  await desktopInput(17, async () => {});
  await desktopInput(17, async () => {});
  flush();
  expect(desktopViewer(17)).toBe(false);
  expect(viewerBounds(17)).toBeUndefined();
  expect(fit).toHaveBeenCalledTimes(1);
  stop?.();
});

it.each([true, false])(
  "holds the native writer queue until the user chooses (accept %s)",
  async (take) => {
    const errors = vi.fn();
    const queue = new BoundedPtyWriter(errors);
    const bytes: number[] = [];
    let other = true;
    queue.attach({
      id: 17,
      write: (batch) =>
        desktopInput(17, async (confirmation) => {
          if (confirmation === "2") other = false;
          if (other) throw "control-required:2";
          bytes.push(...batch);
        }),
    });
    queue.enqueue(Uint8Array.of(1));
    await vi.waitFor(() =>
      expect(document.querySelectorAll('[role="alertdialog"]')).toHaveLength(1),
    );
    queue.enqueue(Uint8Array.of(2, 3));
    expect(bytes).toEqual([]);
    document
      .querySelectorAll<HTMLButtonElement>('[role="alertdialog"] button')
      [take ? 1 : 0].click();
    await vi.waitFor(() => expect(queue.pendingBytes).toBe(0));
    expect(bytes).toEqual(take ? [1, 2, 3] : []);
    expect(errors).not.toHaveBeenCalled();
    queue.dispose();
  },
);

it("cancels if the pane closes while the takeover dialog loads", async () => {
  const pane = document.createElement("div");
  pane.dataset.controlPty = "17";
  document.body.append(pane);
  const write = vi.fn(async () => {
    throw new Error("control-required:3");
  });
  const input = desktopInput(17, write);
  // The write rejection starts the lazy import before this continuation.
  await Promise.resolve();
  pane.remove();
  await expect(input).rejects.toBeInstanceOf(InputDeclined);
  expect(write).toHaveBeenCalledTimes(1);
  expect(document.querySelector('[role="alertdialog"]')).toBeNull();
});
