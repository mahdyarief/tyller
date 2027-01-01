import { OptionList } from "@/ui/option-list";
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

afterEach(cleanup);

it("numbers every option, names it without the number and reports the choice only on Send answer", () => {
  const pick = vi.fn();
  const view = render(() => (
    <OptionList label="Answers" options={[{ label: "Continue", recommended: true }, { label: "Cancel" }]} onAnswer={pick} />
  ));
  expect(view.getByRole("group", { name: "Answers" })).toBeTruthy();
  const [first, second, send] = view.getAllByRole<HTMLButtonElement>("button");
  expect([first.dataset.number, second.dataset.number]).toEqual(["1", "2"]);
  expect(view.getByRole("button", { name: "Continue Recommended" })).toBe(first);
  expect(view.getAllByText("Recommended")).toHaveLength(1);
  // One long answer must not stretch the others. The heights are measured in Chrome.
  expect(first.parentElement!.className).not.toContain("auto-rows");
  for (const row of [first, second]) expect(row.className).toMatch(/\bmin-h-9\b.*pointer-coarse:min-h-11/);
  fireEvent.click(view.getByRole("button", { name: "Cancel" }));
  flush();
  expect([first, second].map((row) => row.getAttribute("aria-pressed"))).toEqual(["false", "true"]);
  expect(pick).not.toHaveBeenCalled();
  fireEvent.click(send);
  expect(pick.mock.calls).toEqual([[1]]);
});

it("chooses by number only while the list has the focus, and opens a field at once", () => {
  const pick = vi.fn();
  const view = render(() => (
    <OptionList label="Answers" question="When?" options={[{ label: "Today" }, { label: "Tomorrow" }, { label: "Other", opens: true }]} onAnswer={pick} />
  ));
  const [first, second, other, send] = view.getAllByRole<HTMLButtonElement>("button");
  expect([send.getAttribute("aria-label"), send.disabled]).toEqual(["Send answer to When?", true]);
  fireEvent.keyDown(document.body, { key: "2" });
  fireEvent.keyDown(first, { key: "2", ctrlKey: true });
  flush();
  expect(second.getAttribute("aria-pressed")).toBe("false");
  fireEvent.keyDown(first, { key: "2" });
  flush();
  expect(second.getAttribute("aria-pressed")).toBe("true");
  expect(document.activeElement).toBe(second);
  fireEvent.keyDown(first, { key: "9" });
  expect(pick).not.toHaveBeenCalled();
  expect(other.hasAttribute("aria-pressed")).toBe(false);
  fireEvent.keyDown(first, { key: "3" });
  expect(pick.mock.calls).toEqual([[2]]);
});

it("never sends the form around it, and a disabled list takes no answer", () => {
  const [off, disable] = createSignal(false);
  const pick = vi.fn(), submit = vi.fn((e: Event) => e.preventDefault());
  const view = render(() => (
    <form onSubmit={submit}>
      <OptionList label="Answers" options={[{ label: "Continue" }]} disabled={off()} onAnswer={pick} />
    </form>
  ));
  const [option, button] = view.getAllByRole<HTMLButtonElement>("button");
  fireEvent.click(option);
  flush();
  fireEvent.click(button);
  expect(pick).toHaveBeenCalledTimes(1);
  disable(true);
  flush();
  fireEvent.click(button);
  expect(pick).toHaveBeenCalledTimes(1);
  expect(submit).not.toHaveBeenCalled();
});
