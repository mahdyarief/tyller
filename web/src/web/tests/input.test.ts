import { describe, expect, it } from "vitest";
import { encodeKeydown } from "../terminal/input";
import type { AdaptedGhosttyTerminalModel } from "@/features/terminal/ghostty/AdaptedGhosttyTerminalModel";
import { Key, Mods } from "@tyller/ghostty-core/protocol";

// buildKeyEvent output: numeric Key enum + Mods bitmask (keyRouting.ts).
type CapturedKey = {
  key: number;
  mods: number;
  text?: string;
  getModifierState?: (name: string) => boolean;
};

function fakeModel(bytes: number[]) {
  const captured: { data: CapturedKey | null } = { data: null };
  const model = {
    kittyKeyboardFlags: () => 0,
    mode: () => false,
    encodeKey: (data: CapturedKey) => {
      captured.data = data as CapturedKey;
      return Uint8Array.from(bytes);
    },
  } as unknown as AdaptedGhosttyTerminalModel;
  return { model, captured };
}

describe("encodeKeydown with a real DOM KeyboardEvent", () => {
  it("Enter: prototype key/code survive normalization and encode to CR", () => {
    const { model, captured } = fakeModel([13]);
    const event = new KeyboardEvent("keydown", {
      key: "Enter",
      code: "Enter",
      bubbles: true,
    });
    // jsdom keeps key/code on the prototype; an object spread would drop
    // them (event.key undefined -> .length throw, the Stage 4b crash).
    expect(Object.keys(event)).not.toContain("key");
    expect(event.key).toBe("Enter");
    let bytes: Uint8Array | null = null;
    expect(() => {
      bytes = encodeKeydown(model, event);
    }).not.toThrow();
    expect(bytes).not.toBeNull();
    expect(Array.from(bytes!)).toEqual([13]); // "\r"
    expect(captured.data).not.toBeNull();
    // buildKeyEvent resolves code "Enter" via KEY_MAP; a dropped code
    // would have thrown or produced the unmapped path instead.
    expect(captured.data!.key).toBe(Key.ENTER);
    expect(captured.data!.mods).toBe(0);
  });

  it("modifier flags and options.ctrl/alt reach the encoder mods bitmask", () => {
    const { model, captured } = fakeModel([1]);
    const event = new KeyboardEvent("keydown", {
      key: "a",
      code: "KeyA",
      shiftKey: true,
    });
    encodeKeydown(model, event, { ctrl: true });
    expect(captured.data!.key).toBe(Key.A);
    expect(captured.data!.mods & Mods.CTRL).toBe(Mods.CTRL);
    expect(captured.data!.mods & Mods.SHIFT).toBe(Mods.SHIFT);
    expect(captured.data!.mods & Mods.ALT).toBe(0);
    expect(captured.data!.mods & Mods.SUPER).toBe(0);
  });

  it("unmapped code with a printable key still encodes the char", () => {
    const { model } = fakeModel([120]);
    const event = new KeyboardEvent("keydown", { key: "x", code: "Unidentified" });
    const bytes = encodeKeydown(model, event);
    expect(bytes).not.toBeNull();
    expect(new TextDecoder().decode(bytes!)).toBe("x");
  });

  it("a soft keyboard's key without a code still encodes", () => {
    const { model, captured } = fakeModel([13]);
    const enter = new KeyboardEvent("keydown", { key: "Enter" });
    expect(Array.from(encodeKeydown(model, enter)!)).toEqual([13]);
    expect(captured.data!.key).toBe(Key.ENTER);
    const c = new KeyboardEvent("keydown", { key: "c" });
    expect(Array.from(encodeKeydown(model, c)!)).toEqual([0x63]);
    expect(Array.from(encodeKeydown(model, c, { ctrl: true })!)).toEqual([3]);
    expect(Array.from(encodeKeydown(model, c, { shift: true })!)).toEqual([
      0x43,
    ]);
    const none = new KeyboardEvent("keydown", { key: "Unidentified" });
    expect(encodeKeydown(model, none)).toBeNull();
  });
});
