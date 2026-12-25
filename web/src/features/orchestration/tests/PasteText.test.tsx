import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { PasteText, pasteHint } from "../PasteText";

const LINUX = "Mozilla/5.0 (X11; Linux x86_64)";
const client = (userAgent: string, coarse = false, clipboard?: unknown) => {
  vi.stubGlobal("navigator", { userAgent, clipboard });
  vi.stubGlobal("matchMedia", () => ({ matches: coarse }));
};
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(document, "execCommand");
});
const press = (name = "Copy & open tab") =>
  fireEvent.click(screen.getByRole("button", { name }));

it("copies inside the click, and only then opens the tab", async () => {
  let finish = () => {};
  const writeText = vi.fn(
    () => new Promise<void>((resolve) => (finish = resolve)),
  );
  client(LINUX, false, { writeText });
  const focus = vi.fn();
  render(() => <PasteText text="Do the thing" tabId={7} focus={focus} />);
  press();
  expect(writeText).toHaveBeenCalledWith("Do the thing");
  await Promise.resolve();
  expect(focus).not.toHaveBeenCalled();
  finish();
  await waitFor(() => expect(focus).toHaveBeenCalledWith(7));
  expect(focus).toHaveBeenCalledTimes(1);
});

it("copies over plain HTTP, without navigator.clipboard", async () => {
  client(LINUX);
  const setData = vi.fn();
  Object.assign(document, {
    execCommand: () => {
      const event = new Event("copy", { bubbles: true, cancelable: true });
      Object.assign(event, { clipboardData: { setData } });
      document.dispatchEvent(event);
      return true;
    },
  });
  const focus = vi.fn();
  render(() => <PasteText text="Do the thing" tabId={7} focus={focus} />);
  press();
  expect(setData).toHaveBeenCalledWith("text/plain", "Do the thing");
  await waitFor(() => expect(focus).toHaveBeenCalledWith(7));
});

it("stays, says so and selects the text when copying fails", async () => {
  client(LINUX);
  const focus = vi.fn();
  render(() => <PasteText text="Do the thing" tabId={7} focus={focus} />);
  expect(screen.queryByRole("button", { name: "Open tab" })).toBeNull();
  press();
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain("Couldn't copy");
  expect(focus).not.toHaveBeenCalled();
  expect(getSelection()?.toString()).toBe("Do the thing");
  press("Open tab");
  expect(focus).toHaveBeenCalledWith(7);
});

it("only copies when the tab is gone", () => {
  client(LINUX);
  render(() => <PasteText text="Do the thing" focus={vi.fn()} />);
  expect(screen.queryByRole("button", { name: "Copy & open tab" })).toBeNull();
  expect(screen.getByRole("button", { name: "Copy" })).toBeTruthy();
});

it.each([
  ["Linux", LINUX, false, "press Ctrl+V and Enter"],
  ["Windows", "Windows NT 10.0", false, "press Ctrl+V and Enter"],
  ["a Mac", "Macintosh; Intel Mac OS X", false, "press Cmd+V and Enter"],
  ["a phone", "Linux; Android 15", true, "paste it and press Enter"],
] as const)("names the keys that paste: %s", (_name, agent, coarse, how) => {
  client(agent, coarse);
  expect(pasteHint("helper")).toBe(`Copy the task, then ${how} in "helper".`);
});
