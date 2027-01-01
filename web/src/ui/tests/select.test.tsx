import { Select } from "@/ui/select";
import { quietSolid } from "@/ui/tests/quietSolid";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

afterEach(cleanup);

it("opens, navigates, commits and dismisses a modal select", async () => {
  await quietSolid(async () => {
    const change = vi.fn();
    const scrollTo = vi.spyOn(window, "scrollTo").mockImplementation(() => {});
    const view = render(() => {
      const [value, setValue] = createSignal("Alpha");
      return (
        <>
          <button type="button">Outside</button>
          <Select
            label="Choice"
            value={value()}
            options={[
              { value: "Alpha", label: "Alpha" },
              { value: "Bravo", label: "Bravo" },
              { value: "Charlie", label: "Charlie" },
            ]}
            onChange={(option) => {
              change(option);
              setValue(option);
            }}
          />
        </>
      );
    });
    const trigger = screen.getByRole("button", { name: /Choice/ });
    const outside = screen.getByRole("button", { name: "Outside" });
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    flush();
    await vi.dynamicImportSettled();
    flush();
    const alpha = screen.getByRole("option", { name: "Alpha" });
    await vi.waitFor(() => expect(document.activeElement).toBe(alpha));
    fireEvent.keyDown(alpha, { key: "ArrowDown" });
    await vi.waitFor(() =>
      expect(document.activeElement).toBe(
        screen.getByRole("option", { name: "Bravo" }),
      ),
    );
    fireEvent.keyDown(screen.getByRole("option", { name: "Bravo" }), {
      key: "Enter",
    });
    await vi.waitFor(() => expect(change).toHaveBeenLastCalledWith("Bravo"));
    await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
    await vi.waitFor(() => expect(document.activeElement).toBe(trigger));

    fireEvent.click(trigger);
    fireEvent.keyDown(await screen.findByRole("listbox"), { key: "Escape" });
    await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());

    fireEvent.keyDown(trigger, { key: "Enter" });
    await screen.findByRole("listbox");
    await new Promise((resolve) => setTimeout(resolve, 0));
    fireEvent.pointerDown(outside, { button: 0, pointerType: "mouse" });
    await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());

    fireEvent.keyDown(trigger, { key: "Enter" });
    await screen.findByRole("listbox");
    view.unmount();
    flush();
    expect(screen.queryByRole("listbox")).toBeNull();
    scrollTo.mockRestore();
  });
});

it("passes an optional description to the trigger only when given", () => {
  const options = [
    { value: "Alpha", label: "Alpha" },
    { value: "Bravo", label: "Bravo" },
  ];
  const withHelp = render(() => (
    <>
      <p id="select-help">Choose one</p>
      <Select
        label="Choice"
        value="Alpha"
        options={options}
        onChange={() => {}}
        describedBy="select-help"
      />
    </>
  ));
  expect(
    screen
      .getByRole("button", { name: /Choice/ })
      .getAttribute("aria-describedby"),
  ).toBe("select-help");
  withHelp.unmount();
  const withoutHelp = render(() => (
    <Select
      label="Choice"
      value="Alpha"
      options={options}
      onChange={() => {}}
    />
  ));
  expect(
    screen
      .getByRole("button", { name: /Choice/ })
      .getAttribute("aria-describedby"),
  ).toBeNull();
  withoutHelp.unmount();
});

it("shows icons and stays closed while disabled", async () => {
  const [disabled, setDisabled] = createSignal(true);
  render(() => (
    <Select
      label="Agent"
      value="a"
      options={[{ value: "a", label: "A", icon: () => <svg data-icon="a" /> }]}
      disabled={disabled()}
      onChange={() => {}}
    />
  ));
  const trigger = screen.getByRole<HTMLButtonElement>("button", {
    name: "Agent A",
  });
  expect(trigger.disabled).toBe(true);
  expect(trigger.querySelector('[data-icon="a"]')).not.toBeNull();
  fireEvent.click(trigger);
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  setDisabled(false);
  flush();
  fireEvent.click(trigger);
  const option = await screen.findByRole("option", { name: "A" });
  expect(option.querySelector('[data-icon="a"]')).not.toBeNull();
});

it.each([
  [
    "mouse",
    (option: HTMLElement) => {
      fireEvent.pointerDown(option, { button: 0, pointerType: "mouse" });
      fireEvent.pointerUp(option, { button: 0, pointerType: "mouse" });
      fireEvent.click(option);
    },
  ],
  [
    "touch",
    (option: HTMLElement) => {
      fireEvent.pointerDown(option, { button: 0, pointerType: "touch" });
      fireEvent.pointerUp(option, { button: 0, pointerType: "touch" });
      fireEvent.click(option);
    },
  ],
  [
    "Enter",
    (option: HTMLElement) => fireEvent.keyDown(option, { key: "Enter" }),
  ],
  ["Space", (option: HTMLElement) => fireEvent.keyDown(option, { key: " " })],
])("closes on the present choice by %s without a change", async (_, choose) => {
  const change = vi.fn();
  render(() => (
    <Select
      label="Choice"
      value="Bravo"
      options={[
        { value: "Alpha", label: "Alpha" },
        { value: "Bravo", label: "Bravo" },
      ]}
      onChange={change}
    />
  ));
  const trigger = screen.getByRole("button", { name: "Choice Bravo" });
  fireEvent.click(trigger);
  choose(await screen.findByRole("option", { name: "Bravo" }));
  await vi.waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
  await vi.waitFor(() => expect(document.activeElement).toBe(trigger));
  expect(change).not.toHaveBeenCalled();
});

it.each([
  ["left", { left: 28, right: 349 }, "325px"],
  ["right", { left: 264, right: 349 }, "325px"],
])("keeps the list of a %s trigger inside its popover", async (_, box, room) => {
  const rect = (left: number, right: number) =>
    ({ left, right, top: 0, bottom: 28, width: right - left, height: 28 }) as DOMRect;
  render(() => (
    <div data-slot="popover-content">
      <Select
        label="Task"
        value="a"
        options={[{ value: "a", label: "A long task ".repeat(20) }]}
        onChange={() => {}}
      />
    </div>
  ));
  const trigger = screen.getByRole("button", { name: /Task/ });
  trigger.getBoundingClientRect = () => rect(box.left, box.right);
  const panel = trigger.closest<HTMLElement>('[data-slot="popover-content"]');
  if (panel) panel.getBoundingClientRect = () => rect(16, 361);
  fireEvent.click(trigger);
  const list = (await screen.findByRole("listbox")).parentElement;
  expect(list?.style.getPropertyValue("--select-room")).toBe(room);
  // The page width bounds the list even before the first measurement.
  expect(list?.className).toContain("min(var(--select-room),100vw-1rem,");
});
