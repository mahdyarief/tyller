import { DateInput } from "../date-input";
import { NumberInput } from "../number-input";
import { flush } from "solid-js";
import { Disclosure } from "../disclosure";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { Radio } from "../radio";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("keeps native radio grouping, form values and disabled choices", () => {
  const { container } = render(() => (
    <form>
      <Radio name="mode" value="one" checked />
      <Radio name="mode" value="two" />
      <Radio name="mode" value="three" disabled />
    </form>
  ));
  const radios = screen.getAllByRole("radio");
  fireEvent.click(radios[1]);
  radios[2].click();
  expect(new FormData(container.querySelector("form") ?? undefined).getAll("mode")).toEqual(["two"]);
});

it("retains native disclosure state and keyboard semantics", () => {
  render(() => <Disclosure summary="More">Body</Disclosure>);
  const summary = screen.getByText("More").closest("summary");
  expect(summary?.parentElement?.tagName).toBe("DETAILS");
  summary?.click();
  expect(summary?.parentElement?.hasAttribute("open")).toBe(true);
});

it("keeps number limits, names and disabled fields native", () => {
  const { container } = render(() => (
    <form><NumberInput name="hourly" value="4" min="1" max="7" /><NumberInput name="ignored" disabled /></form>
  ));
  const field = screen.getAllByRole<HTMLInputElement>("spinbutton")[0];
  expect(new FormData(container.querySelector("form") ?? undefined).get("hourly")).toBe("4");
  field.value = "9";
  expect(field.validity.rangeOverflow).toBe(true);
});

it("keeps date typing and bounds on a coarse pointer without a second picker", () => {
  vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener() {}, removeEventListener() {} }));
  const change = vi.fn();
  render(() => <DateInput label="Date" value="2026-03-12" min="2026-03-10" onChange={change} />);
  expect(screen.queryByRole("button")).toBeNull();
  const input = screen.getByLabelText<HTMLInputElement>("Date");
  expect(input.type).toBe("date");
  fireEvent.change(input, { target: { value: "2026-03-01" } });
  expect(change).not.toHaveBeenCalled();
  fireEvent.change(input, { target: { value: "2026-03-11" } });
  expect(change).toHaveBeenCalledWith("2026-03-11");
});

it("moves by keyboard and selects only inside the calendar range", async () => {
  const change = vi.fn();
  render(() => <DateInput label="Date" value="2026-03-12" min="2026-03-11" max="2026-03-13" onChange={change} />);
  fireEvent.click(screen.getByRole("button", { name: "Choose Date" }));
  const panel = await screen.findByRole("dialog");
  const selected = panel.querySelector<HTMLElement>("[data-selected]");
  expect(selected?.textContent).toBe("12");
  const disabled = panel.querySelector<HTMLElement>('[role="button"][aria-disabled="true"]');
  expect(disabled).toBeTruthy();
  disabled?.click();
  expect(change).not.toHaveBeenCalled();
  selected?.focus();
  fireEvent.keyDown(document.activeElement as HTMLElement, { key: "ArrowRight" });
  flush();
  expect(document.activeElement?.textContent).toBe("13");
  fireEvent.keyDown(document.activeElement as HTMLElement, { key: "Enter" });
  flush();
  expect(change).toHaveBeenCalledWith("2026-03-13");
});
