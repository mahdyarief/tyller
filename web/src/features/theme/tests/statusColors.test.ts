// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, expect, it } from "vitest";
import { applyTheme, clearTheme } from "../applyTheme";
import { getBuiltinTheme } from "../themes";
import { DEFAULT_THEME_ID, type ThemeMode } from "../types";

afterEach(clearTheme);

const css = readFileSync(
  resolve(import.meta.dirname, "../../../app/styles/theme.css"),
  "utf8",
);

const mix = (a: number[], b: number[], fraction: number) =>
  a.map((channel, i) => channel * fraction + b[i] * (1 - fraction));

function luminance(rgb: number[]) {
  const [r, g, b] = rgb.map((v) =>
    v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4,
  );
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

// jsdom does not composite color-mix. Read the stylesheet and the actual
// inline overrides, then evaluate just the status palette's sRGB mixes.
function palette(mode: ThemeMode) {
  const values = new Map<string, string>();
  for (const [, selector, body] of css.matchAll(
    /^(:root|\.dark)\s*\{([^}]+)\}/gm,
  )) {
    if (selector === ".dark" && mode !== "dark") continue;
    for (const [, key, value] of body.matchAll(/--([\w-]+):\s*([^;]+);/g))
      values.set(key, value);
  }
  const raw = (key: string) =>
    document.documentElement.style.getPropertyValue(`--${key}`) ||
    values.get(key);
  function color(key: string): number[] {
    const value = raw(key);
    if (value?.match(/^#[\da-f]{6}$/i))
      return [1, 3, 5].map(
        (i) => Number.parseInt(value.slice(i, i + 2), 16) / 255,
      );
    const alias = value?.match(/^var\(--([\w-]+)\)$/);
    if (alias) return color(alias[1]);
    const blend = value?.match(
      /^color-mix\(in srgb, var\(--([\w-]+)\) (\d+)%, var\(--([\w-]+)\)\)$/,
    );
    if (!blend) throw new Error(`Unknown color for ${key}: ${value}`);
    return mix(color(blend[1]), color(blend[3]), Number(blend[2]) / 100);
  }
  return { color, raw };
}

for (const id of [
  DEFAULT_THEME_ID,
  "nord",
  "solarized",
  "everforest",
  "catppuccin",
]) {
  it.each(["light", "dark"] as const)(
    `${id} %s keeps task and quota colors legible`,
    (mode) => {
      const theme = getBuiltinTheme(id);
      if (!theme) throw new Error(id);
      applyTheme(theme, mode);
      const { color, raw } = palette(mode);
      const check = (
        token: string,
        surface: string,
        background = color(surface),
        target = 4.5,
      ) => {
        const [low, high] = [
          luminance(color(`status-${token}`)),
          luminance(background),
        ].sort((a, b) => a - b);
        expect(
          (high + 0.05) / (low + 0.05),
          `${token} on ${surface}`,
        ).toBeGreaterThanOrEqual(target);
      };
      check("phase", "muted");
      for (const surface of [
        "card",
        "popover",
        "background",
        "sidebar",
        "muted",
        "accent",
      ]) {
        for (const token of [
          "decision",
          "failure",
          "emerald",
          "text",
          "context",
          "action",
        ])
          check(token, surface);
        check("focus", surface, color(surface), 3);
      }
      const text = color("status-text");
      const card = color("card");
      check(
        "failure",
        "quota button hover",
        mix(text, color("background"), 0.07),
      );
      check("failure", "panel hover", mix(text, card, 0.07));
      check("failure", "failed pill", mix(color("status-failure"), card, 0.08));
      // A destructive button is tinted with its own color, more on hover.
      const tint = mode === "dark" ? 0.12 : 0.15;
      for (const surface of ["background", "popover", "card"])
        check(
          "failure",
          `destructive button on ${surface}`,
          mix(color("status-failure"), color(surface), tint),
        );
      // OptionList tints a pressed row, then tints its number again.
      const pressed = mix(text, card, 0.15);
      check("text", "choice number", mix(text, pressed, 0.08));
      check("text", "pressed recommendation", mix(text, card, 0.2));
      check("focus", "pressed recommendation", mix(text, card, 0.2), 3);
      const track = raw("sidebar-border");
      if (!track?.startsWith("rgba("))
        throw new Error("Expected translucent track");
      const [r, g, b, alpha] = track.slice(5, -1).split(",").map(Number);
      const bar = mix([r / 255, g / 255, b / 255], color("sidebar"), alpha);
      for (const token of ["focus", "failure"])
        check(token, "quota track", bar, 3);
    },
  );
}

it("uses a single variant's contrast direction and clears it on switching back", () => {
  const nord = getBuiltinTheme("nord");
  if (!nord?.variants.dark) throw new Error("Missing Nord dark");
  applyTheme({ ...nord, variants: { dark: nord.variants.dark } }, "light");
  const fallback = palette("light").color;
  expect(fallback("status-ink")).toEqual([1, 1, 1]);
  expect(fallback("status-failure")).toEqual(fallback("status-failure-dark"));
  expect(document.documentElement.style.getPropertyValue("--destructive")).toBe(
    nord.variants.dark.colors?.destructive,
  );
  expect(
    document.documentElement.style.getPropertyValue("--terminal-ansi-blue"),
  ).toBe(nord.variants.dark.terminal?.ansi?.[4]);
  applyTheme(nord, "light");
  expect(palette("light").color("status-ink")).toEqual([0, 0, 0]);
});
