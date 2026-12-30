import { OptionList } from "@/ui/option-list";
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

afterEach(cleanup);

it("numbers every option, names it without the number and reports which one was picked", () => {
  const pick = vi.fn();
  const view = render(() => (
    <OptionList label="Answers" options={[{ label: "Continue", recommended: true }, { label: "Cancel" }]} onPick={pick} />
  ));
  expect(view.getByRole("group", { name: "Answers" })).toBeTruthy();
  const [first, second] = view.getAllByRole("button");
  expect([first.dataset.number, second.dataset.number]).toEqual(["1", "2"]);
  expect(view.getByRole("button", { name: "Continue Recommended" })).toBe(first);
  expect(view.getAllByText("Recommended")).toHaveLength(1);
  // One long answer must not stretch the others. The heights are measured in Chrome.
  expect(first.parentElement!.className).not.toContain("auto-rows");
  for (const row of [first, second]) expect(row.className).toMatch(/\bmin-h-9\b.*pointer-coarse:min-h-11/);
  fireEvent.click(view.getByRole("button", { name: "Cancel" }));
  expect(pick.mock.calls).toEqual([[1]]);
});

it("never sends the form around it, and a disabled list takes no answer", () => {
  const [off, disable] = createSignal(false);
  const pick = vi.fn(), submit = vi.fn((e: Event) => e.preventDefault());
  const view = render(() => (
    <form onSubmit={submit}>
      <OptionList label="Answers" options={[{ label: "Continue" }]} disabled={off()} onPick={pick} />
    </form>
  ));
  const button = view.getByRole<HTMLButtonElement>("button");
  fireEvent.click(button);
  expect(pick).toHaveBeenCalledTimes(1);
  disable(true);
  flush();
  fireEvent.click(button);
  expect(pick).toHaveBeenCalledTimes(1);
  expect(submit).not.toHaveBeenCalled();
});
