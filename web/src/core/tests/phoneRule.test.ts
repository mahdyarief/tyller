import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { movesFocus, NARROW_QUERY } from "../useNarrowViewport";

afterEach(() => vi.unstubAllGlobals());

it("is one rule in the code and in the max-md variant", () => {
  const css = readFileSync(
    join(import.meta.dirname, "../../app/styles/globals.css"),
    "utf8",
  );
  const rule = /@custom-variant max-md \{\s*@media ([^{]+?) \{/.exec(css)?.[1];
  expect(
    rule
      ?.replace("width < 48rem", "max-width: 767px")
      .replace(/device-(width|height) <= /g, "max-device-$1: "),
  ).toBe(NARROW_QUERY);
});

it("lets only Tab show a hint on touch, where letters come from a screen keyboard", () => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(pointer: coarse)",
  }));
  expect([movesFocus("Tab"), movesFocus("a"), movesFocus("")]).toEqual([
    true,
    false,
    false,
  ]);
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  expect(movesFocus("a")).toBe(true);
});
