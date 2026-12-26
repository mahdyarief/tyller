import { fireEvent, screen, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createReconnectModal } from "../runtime/ReconnectModal";

const title = "Reconnecting to Tyller...";
const modal = () => screen.queryByRole("alertdialog", { name: title });
const reload = vi.fn();
const setVisible = createReconnectModal(reload);

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.spyOn(window, "scrollTo").mockImplementation(() => {});
  document.body.innerHTML = '<div id="root"><textarea>terminal output</textarea></div>';
  screen.getByRole("textbox").focus();
});

afterEach(() => {
  setVisible(false);
  flush();
  vi.useRealTimers();
  vi.restoreAllMocks();
  reload.mockClear();
  document.body.replaceChildren();
});

function advance(ms: number) {
  vi.advanceTimersByTime(ms);
  flush();
}

it("cancels a brief drop and measures a new delay from the next drop", () => {
  setVisible(true);
  advance(999);
  expect(modal()).toBeNull();
  setVisible(false);
  advance(1000);
  expect(modal()).toBeNull();

  setVisible(true);
  advance(500);
  setVisible(true);
  advance(500);
  expect(
    screen.getByRole("alertdialog", {
      name: title,
      description: "Your terminals keep running. This closes by itself when the connection is back.",
    }),
  ).toBeTruthy();
});

it("blocks the page, focuses Reload now and restores the terminal on reconnect", async () => {
  const terminal = screen.getByRole("textbox");
  const root = document.getElementById("root");
  setVisible(true);
  await vi.advanceTimersByTimeAsync(1000);
  flush();
  vi.useRealTimers();
  const button = screen.getByRole("button", { name: "Reload now" });
  await waitFor(() => expect(document.activeElement).toBe(button), { timeout: 2000 });
  expect(root?.inert).toBe(true);
  const shortcut = vi.fn();
  window.addEventListener("keydown", shortcut);
  try {
    fireEvent.keyDown(button, { key: "w", ctrlKey: true });
    fireEvent.keyDown(button, { key: "Escape" });
    expect(shortcut).not.toHaveBeenCalled();
    expect(modal()).toBeTruthy();
  } finally {
    window.removeEventListener("keydown", shortcut);
  }

  setVisible(false);
  flush();
  expect(modal()).toBeNull();
  expect(root?.inert).toBe(false);
  await waitFor(() => expect(document.activeElement).toBe(terminal));
  expect(terminal).toHaveProperty("value", "terminal output");
  expect(reload).not.toHaveBeenCalled();
});

it("reloads on the button action", () => {
  setVisible(true);
  advance(1000);
  fireEvent.click(screen.getByRole("button", { name: "Reload now" }));
  expect(reload).toHaveBeenCalledOnce();
});
