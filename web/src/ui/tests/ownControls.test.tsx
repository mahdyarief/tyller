import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { Radio } from "../radio";

afterEach(() => {
  cleanup();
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
