import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { SearchInput } from "../search-input";

afterEach(cleanup);

it("clears and keeps focus before passing a second Escape to the panel", () => {
  const [value, setValue] = createSignal("atlas");
  const close = vi.fn();
  render(() => <SearchInput aria-label="Models" placeholder="Search" value={value()} onValue={setValue} onKeyDown={close} />);
  const input = screen.getByRole<HTMLInputElement>("searchbox");
  fireEvent.keyDown(input, { key: "Escape" });
  flush();
  expect(input.value).toBe("");
  expect(document.activeElement).toBe(input);
  expect(close).not.toHaveBeenCalled();
  fireEvent.keyDown(input, { key: "Escape" });
  expect(close).toHaveBeenCalledOnce();
  fireEvent.input(input, { target: { value: "query" } });
  flush();
  fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
  flush();
  expect(input.value).toBe("");
  expect(document.activeElement).toBe(input);
});

it("disables the clear action with the field", () => {
  const change = vi.fn();
  render(() => <SearchInput aria-label="Models" placeholder="Search" value="a" disabled onValue={change} />);
  screen.getByRole("button").click();
  expect(change).not.toHaveBeenCalled();
});
