import { cleanup, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { LoadingStatus } from "../loading-status";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

it.each(["sheet", undefined] as const)("only shows %s after 200 ms", shape => {
  vi.useFakeTimers();
  const { container } = render(() => <LoadingStatus label="Loading…" shape={shape} />);
  expect(screen.getByRole("status").textContent).toContain("Loading…");
  const selector = shape ? "[data-slot=skeleton]" : "svg";
  vi.advanceTimersByTime(199);
  flush();
  expect(container.querySelector(selector)).toBeNull();
  vi.advanceTimersByTime(1);
  flush();
  expect(container.querySelector(selector)).toBeTruthy();
});
