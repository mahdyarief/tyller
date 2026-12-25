import { describe, expect, it } from "vitest";
import { GIT_TEXT } from "../FileRowHoverCard";

const luminance = (hex: string) => {
  const [r, g, b] = [1, 3, 5]
    .map((i) => Number.parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: string, b: string) => {
  const [x, y] = [luminance(a), luminance(b)].sort((m, n) => n - m);
  return (x + 0.05) / (y + 0.05);
};

// Default light theme: popover, sidebar, hovered row (foreground 7% on sidebar), selected row.
const LIGHT_BACKGROUNDS = ["#ffffff", "#f5f6f7", "#e5e6e7", "#e5e5e5"];

describe("git colours in the light theme", () => {
  for (const [code, classes] of Object.entries(GIT_TEXT)) {
    it(`${code} reads at 4.5:1 or more`, () => {
      const light = classes.match(/^text-\[(#[0-9a-f]{6})\]/i)?.[1];
      expect(light).toBeDefined();
      for (const background of LIGHT_BACKGROUNDS)
        expect(contrast(light as string, background)).toBeGreaterThanOrEqual(4.5);
      expect(classes).toMatch(/ dark:text-/);
    });
  }
});
