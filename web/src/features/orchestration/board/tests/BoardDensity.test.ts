// @vitest-environment node
import { readFileSync } from "node:fs";
import { expect, it } from "vitest";

const read = (name: string) =>
  readFileSync(new URL(`../${name}`, import.meta.url), "utf8");

it("keeps compact type and spacing in every Board column including Needs you", () => {
  const css = read("board.css").split("@media")[0];
  const column = read("BoardColumn.tsx");
  expect(read("BoardHeader.tsx")).toContain("text-base font-bold");
  expect(column).toMatch(/<h3[\s\S]*?text-sm font-semibold/);
  expect(css).toMatch(
    /\[data-slot="toggle-group-item"\]\s*\{\s*font-size: 0\.875rem/,
  );
  expect(column).toContain("grid grid-cols-1 gap-1 p-0.5");
  expect(css).toContain("text-[0.8125rem]/[1.125rem] font-semibold");
  expect(css).toMatch(/\.board-context\s*\{\s*@apply text-xs/);
  expect(css).toContain("px-2.5 py-1.5");
  expect(css).toMatch(/\.board-request, \.board-details\)[^{]*\{[^}]*gap-0\.5/);
  expect(css).toMatch(/\[data-board-open\]::after\s*\{[^}]*inset: 0/);
  expect(read("board.css")).toMatch(
    /\[data-board-card\]\s*\{\s*min-height: 44px/,
  );
});
