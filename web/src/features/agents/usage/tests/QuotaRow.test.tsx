import { cleanup, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it } from "vitest";
import { StateWord, Windows } from "../ClientCard";
import type { Reading } from "../usageDisplay";

afterEach(cleanup);

const now = 1_750_000_000_000;
function reading(
  usedPercent: number,
  accountState: Reading["accountState"],
): Reading {
  return {
    accountState,
    quotas: [
      { windowMinutes: 300, usedPercent, resetsAt: now + 60_000, at: now },
    ],
  };
}

function mount(initial: Reading) {
  const [value, update] = createSignal(initial);
  render(() => (
    <>
      <StateWord reading={value()} />
      <Windows provider="example" reading={value()} now={now} />
    </>
  ));
  flush();
  return (next: Reading) => {
    update(next);
    flush();
  };
}

function checkBar(percent: number, color: string) {
  const bar = screen
    .getByRole("listitem")
    .querySelector<HTMLElement>('[aria-hidden="true"] > span');
  expect(bar?.style.width).toBe(`${percent}%`);
  expect(bar?.classList.contains("bg-current")).toBe(true);
  expect(bar?.classList.contains(color)).toBe(true);
  const label = screen.getByText(`${percent}% used`);
  if (percent >= 80) {
    const tones = (element?: HTMLElement | null) =>
      Array.from(element?.classList ?? []).filter(
        (token) => token.startsWith("dark:text-") || token === color,
      );
    const expected = percent < 90 ? [color, "dark:text-amber-400"] : [color];
    expect(tones(label)).toEqual(expected);
    expect(tones(bar)).toEqual(tones(label));
  }
  return label;
}

it("follows the window's used percentage through warning, limit and reset", () => {
  const update = mount(reading(42.5, "ok"));
  expect(checkBar(42.5, "text-koma-accent").className).not.toContain(
    "destructive",
  );
  update(reading(79.9, "ok"));
  checkBar(79.9, "text-koma-accent");
  update(reading(80, "ok"));
  expect(checkBar(80, "text-amber-800").className).toContain("text-amber-800");
  update(reading(89.9, "ok"));
  checkBar(89.9, "text-amber-800");
  update(reading(90, "throttled"));
  expect(checkBar(90, "text-destructive").className).toContain(
    "text-destructive",
  );
  expect(screen.getByText("Status limited")).toBeTruthy();
  expect(screen.queryByText("Limit reached")).toBeNull();
  update(reading(99.9, "throttled"));
  checkBar(99.9, "text-destructive");
  update(reading(100, "exhausted"));
  expect(checkBar(100, "text-destructive").className).toContain(
    "text-destructive",
  );
  expect(screen.getByText("Limit reached").className).toContain(
    "text-destructive",
  );
  update(reading(0, "ok"));
  checkBar(0, "text-koma-accent");
  expect(screen.queryByText("Limit reached")).toBeNull();
});

it("keeps a full window separate from the account status and from missing data", () => {
  const update = mount(reading(100, "unknown"));
  checkBar(100, "text-destructive");
  expect(screen.queryByText("Limit reached")).toBeNull();
  update({ quotas: [], accountState: "unknown" });
  expect(screen.queryByRole("listitem")).toBeNull();
  expect(screen.queryByText(/% used/)).toBeNull();
  expect(screen.getByText("No quota reported yet.")).toBeTruthy();
});
