import WindowOverlays from "@/ui/window-overlays";
import { installTitleHost } from "@/ui/title-host";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

let dispose: () => void;
beforeEach(() => {
  vi.useFakeTimers();
  dispose = installTitleHost();
});
afterEach(() => {
  dispose();
  cleanup();
  vi.useRealTimers();
});

async function advance(ms = 400) {
  await vi.advanceTimersByTimeAsync(ms);
  flush();
}

function over(el: Element) {
  fireEvent.pointerOver(el, { pointerType: "mouse" });
}

it("preserves a title-only name and restores the exact attribute on leave and disposal", async () => {
  const view = render(() => (
    <button type="button" title="  Open files  ">
      <svg />
    </button>
  ));
  const button = view.getByRole("button");
  over(view.container.querySelector("svg") ?? button);
  expect(button.title).toBe("");
  await advance(399);
  expect(screen.queryByRole("tooltip")).toBeNull();
  await advance(1);
  expect(screen.getByRole("tooltip").textContent).toBe("  Open files  ");
  expect(screen.getByRole("button", { name: "Open files" })).toBe(button);
  fireEvent.pointerOut(button);
  expect(button.title).toBe("  Open files  ");
  expect(button.hasAttribute("aria-label")).toBe(false);
  over(button);
  await advance(35);
  dispose();
  expect(button.title).toBe("  Open files  ");
  expect(screen.queryByRole("tooltip")).toBeNull();
});

it("tracks Solid title changes and removal, leaving existing accessibility attributes alone", async () => {
  const [title, setTitle] = createSignal<string | undefined>("First");
  const view = render(() => (
    <button
      type="button"
      title={title()}
      aria-label="Open"
      aria-describedby="info"
    />
  ));
  const button = view.getByRole("button");
  over(button);
  await advance();
  setTitle("Second");
  flush();
  await advance(0);
  expect(screen.getByRole("tooltip").textContent).toBe("Second");
  expect(button.title).toBe("");
  expect(button.getAttribute("aria-label")).toBe("Open");
  expect(button.getAttribute("aria-describedby")).toBe("info");
  setTitle(undefined);
  flush();
  await advance(0);
  expect(screen.queryByRole("tooltip")).toBeNull();
  expect(button.hasAttribute("title")).toBe(false);
});

it("restores the latest title on detached triggers, including a pending mutation", async () => {
  const view = render(() => <button type="button" title="A" />);
  const button = view.getByRole("button");
  over(button);
  await advance();
  button.title = "B";
  await advance(0);
  expect(button.getAttribute("aria-label")).toBe("B");
  button.remove();
  await advance(0);
  expect(button.title).toBe("B");
  expect(button.hasAttribute("aria-label")).toBe(false);
  expect(screen.queryByRole("tooltip")).toBeNull();
});

it("opens a neighbour quickly and does not consume dialog Escape", async () => {
  const onEscape = vi.fn();
  const view = render(() => (
    <dialog open onKeyDown={onEscape}>
      <button type="button" title="A" />
      <button type="button" title="B" />
    </dialog>
  ));
  const [a, b] = view.getAllByRole("button");
  a.focus();
  await advance();
  expect(screen.getByRole("tooltip").closest("dialog")).toBeTruthy();
  b.focus();
  await advance(35);
  expect(screen.getByRole("tooltip").textContent).toBe("B");
  fireEvent.keyDown(b, { key: "Escape" });
  expect(onEscape).toHaveBeenCalledOnce();
  expect(screen.queryByRole("tooltip")).toBeNull();
  expect(b.title).toBe("B");
});

it("skips touch focus and managed surfaces", async () => {
  const view = render(() => (
    <>
      <button type="button" title="Tap" />
      <div class="cm-editor">
        <span title="Editor">text</span>
      </div>
      <div data-terminal-backend="native" title="Terminal" />
      <iframe title="Preview" />
    </>
  ));
  const button = view.getByRole("button");
  fireEvent.pointerOver(button, { pointerType: "touch" });
  fireEvent.pointerDown(button, { pointerType: "touch" });
  button.focus();
  await advance(1000);
  expect(button.title).toBe("Tap");
  for (const label of ["Editor", "Terminal", "Preview"]) {
    over(view.getByTitle(label));
    await advance();
    expect(screen.queryByRole("tooltip")).toBeNull();
  }
});

it("measures duplicate text only after the delay and only shows clipped text", async () => {
  const view = render(() => <span title="file.ts">file.ts</span>);
  const el = view.getByTitle("file.ts");
  const width = vi.fn(() => 50);
  Object.defineProperties(el, {
    clientWidth: { value: 50 },
    scrollWidth: { get: width },
  });
  over(el);
  expect(width).not.toHaveBeenCalled();
  await advance();
  expect(screen.queryByRole("tooltip")).toBeNull();
  fireEvent.pointerOut(el);
  width.mockReturnValue(75);
  over(el);
  await advance();
  expect(screen.getByRole("tooltip").textContent).toBe("file.ts");
});

it("renders heading and rows, marking only a recognised trailing shortcut", async () => {
  const view = render(() => (
    <button
      type="button"
      title={"Usage\nClaude 100% Fable\nOpen (Ctrl+K)\nfile (copy)"}
    />
  ));
  const button = view.getByRole("button");
  over(button);
  await advance();
  const popup = screen.getByRole("tooltip");
  expect(popup.children).toHaveLength(4);
  expect(popup.querySelector("kbd")?.textContent).toBe("Ctrl+K");
  expect(popup.lastElementChild?.textContent).toBe("file (copy)");
  fireEvent.scroll(document);
  expect(screen.queryByRole("tooltip")).toBeNull();
});

it("keeps the title description for a named control and honours a last-moment update", async () => {
  const view = render(() => (
    <button type="button" title="Open a folder">
      Files
    </button>
  ));
  const button = view.getByRole("button");
  over(button);
  await advance();
  expect(button.getAttribute("aria-description")).toBe("Open a folder");
  button.title = "New title";
  fireEvent.pointerDown(button);
  expect(button.title).toBe("New title");
  expect(button.hasAttribute("aria-description")).toBe(false);
  expect(screen.queryByRole("tooltip")).toBeNull();
});

it.each(["blur", "dragstart", "pointercancel"])(
  "closes on %s",
  async (type) => {
    const view = render(() => <button type="button" title="Details" />);
    const button = view.getByRole("button");
    over(button);
    await advance();
    (type === "blur" ? window : button).dispatchEvent(new Event(type));
    expect(screen.queryByRole("tooltip")).toBeNull();
    expect(button.title).toBe("Details");
  },
);

it("loads the shared window host on first keyboard focus and cleans up with the shell", async () => {
  dispose();
  const shell = render(() => <WindowOverlays />);
  const control = render(() => <button type="button" title="Files" />);
  const button = control.getByRole("button");
  button.focus();
  await vi.dynamicImportSettled();
  await advance();
  expect(screen.getByRole("tooltip").textContent).toBe("Files");
  shell.unmount();
  expect(button.title).toBe("Files");
  expect(screen.queryByRole("tooltip")).toBeNull();
});
