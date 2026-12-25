import { expect, it, vi } from "vitest";
import { createInputGuard } from "../terminal/inputGuard";

const encode = (s: string) => new TextEncoder().encode(s);

it("sends neither a prefix nor a suffix across a switch and never replays", () => {
  let pending = true;
  const warn = vi.fn();
  const allow = createInputGuard(() => pending, warn);
  expect(allow(encode("e"))).toBe(false);
  pending = false;
  for (const c of "cho test\r") expect(allow(encode(c))).toBe(false);
  expect(warn).toHaveBeenCalledTimes(1);
  expect(allow(encode("e"))).toBe(true);
});

it("drops an atomic paste and lets Escape clear an interrupted command", () => {
  let pending = true;
  const allow = createInputGuard(() => pending, vi.fn());
  expect(allow(encode("echo ok\n"), true)).toBe(false);
  pending = false;
  expect(allow(encode("a"))).toBe(true);
  pending = true;
  expect(allow(encode("b"))).toBe(false);
  pending = false;
  expect(allow(encode("\x1b"))).toBe(false);
  expect(allow(encode("c"))).toBe(true);
});
