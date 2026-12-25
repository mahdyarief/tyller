import { expect, it } from "vitest";
import { rememberScroll, resumeScroll } from "../terminal/scrollMemory";

it("keeps the line being read when output arrives while away", () => {
  rememberScroll("a", { history: 100, offset: 18 }, 7);
  expect(resumeScroll("b", 140, 9, false)).toBe(0);
  expect(resumeScroll("a", 140, 9, false)).toBe(58);
  expect(resumeScroll("a", 140, 9, false)).toBe(0);
});

it("follows the bottom and ignores recycled or shortened history", () => {
  rememberScroll("a", { history: 100, offset: 0 }, 7);
  expect(resumeScroll("a", 140, 9, false)).toBe(0);
  rememberScroll("a", { history: 100, offset: 18 }, 7);
  expect(resumeScroll("a", 140, 1, false)).toBe(0);
  rememberScroll("a", { history: 100, offset: 18 }, 7);
  expect(resumeScroll("a", 10, 9, true)).toBe(10);
});
