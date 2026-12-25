import { describe, expect, it } from "vitest";
import { composerKeyAction } from "../terminal/composer";
import { applyStickyMods, NO_MODS } from "../terminal/namedKey";

describe("composerKeyAction", () => {
  const key = (k: string, shiftKey = false, composing = false) => ({
    key: k,
    shiftKey,
    composing,
  });
  it("Enter submits, Shift+Enter is a newline (null)", () => {
    expect(composerKeyAction(key("Enter"), "hi", false)).toEqual({ kind: "submit" });
    expect(composerKeyAction(key("Enter", true), "", false)).toBeNull();
  });
  it("composition-safe: composing keys are ignored", () => {
    expect(composerKeyAction(key("a", false, true), "", true)).toBeNull();
    expect(composerKeyAction(key("Enter", false, true), "", false)).toBeNull();
  });
  it("arrow/escape keys pass only on empty text", () => {
    expect(composerKeyAction(key("ArrowUp"), "", false)).toEqual({ kind: "key", code: "ArrowUp" });
    expect(composerKeyAction(key("ArrowUp"), "x", false)).toBeNull();
    expect(composerKeyAction(key("Escape"), "", false)).toEqual({ kind: "key", code: "Escape" });
  });
  it("latched modifiers turn a letter into a char action", () => {
    expect(composerKeyAction(key("c"), "", true)).toEqual({ kind: "char", char: "c" });
    expect(composerKeyAction(key("c"), "x", true)).toBeNull();
  });
});

describe("applyStickyMods", () => {
  it("Ctrl makes control codes, Shift capitalises, Alt prefixes ESC", () => {
    const c = new TextEncoder().encode("c");
    expect(applyStickyMods(c, { ctrl: true, alt: false, shift: false })[0]).toBe(3);
    expect(applyStickyMods(c, { ctrl: false, alt: false, shift: true })[0]).toBe(67);
    expect(applyStickyMods(c, { ctrl: false, alt: true, shift: false })).toEqual(Uint8Array.of(0x1b, 99));
    expect(Array.from(applyStickyMods(c, NO_MODS))).toEqual(Array.from(c));
  });
  it("multi-byte sequences unchanged except Alt prefix", () => {
    const esc = Uint8Array.of(0x1b, 0x5b, 0x41);
    expect(applyStickyMods(esc, { ctrl: true, alt: false, shift: false })).toEqual(esc);
  });
});
