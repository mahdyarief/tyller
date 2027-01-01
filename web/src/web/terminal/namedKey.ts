import { buildKeyEvent, canonicalKittyPress, type KeyboardLike, KITTY_REPORT_EVENT_TYPES } from "@/features/terminal/ghostty/input/keyRouting";
import { KEY_MAP } from "@/features/terminal/ghostty/input/keyTable";
import { KeyAction, type KeyEvent } from "@tyller/ghostty-core/protocol";

/** The phone key row's latched modifiers, applied to its next key. Ported from React namedKey.ts. */
export type StickyMods = { ctrl: boolean; alt: boolean; shift: boolean };

export const NO_MODS: StickyMods = { ctrl: false, alt: false, shift: false };

export type RowKeyCode =
  | "Escape"
  | "Tab"
  | "Enter"
  | "Space"
  | "Backspace"
  | "Delete"
  | "ArrowLeft"
  | "ArrowUp"
  | "ArrowDown"
  | "ArrowRight";

export function encodeRowKey(
  model: {
    encodeKey(event: KeyEvent): Uint8Array;
    kittyKeyboardFlags?(): number;
  },
  code: RowKeyCode,
  mods: StickyMods,
): Uint8Array {
  const name = code === "Space" ? " " : code;
  const event: KeyboardLike = {
    key: name,
    code,
    keyCode: 0,
    shiftKey: mods.shift,
    ctrlKey: mods.ctrl,
    altKey: mods.alt,
    metaKey: false,
    repeat: false,
    isComposing: false,
    defaultPrevented: false,
    getModifierState: () => false,
  };
  const flags = model.kittyKeyboardFlags?.() ?? 0;
  const data = buildKeyEvent(event, KEY_MAP[code], KeyAction.PRESS, flags);
  const press = model.encodeKey(data);
  if (!(flags & KITTY_REPORT_EVENT_TYPES) || press[0] !== 27) return press;
  const release = model.encodeKey({...data, action: KeyAction.RELEASE});
  return Uint8Array.of(...canonicalKittyPress(press), ...release);
}

/** A typed character under latched modifiers. */
export function applyStickyMods(
  bytes: Uint8Array,
  mods: StickyMods,
): Uint8Array {
  let out = bytes;
  if (out.length === 1) {
    let byte = out[0]!;
    if (mods.shift && byte >= 0x61 && byte <= 0x7a) byte -= 0x20;
    if (mods.ctrl && byte >= 0x40 && byte <= 0x7e) byte &= 0x1f;
    out = Uint8Array.of(byte);
  }
  return mods.alt ? Uint8Array.of(0x1b, ...out) : out;
}
