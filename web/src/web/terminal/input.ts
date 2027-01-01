import type { AdaptedGhosttyTerminalModel } from "@/features/terminal/ghostty/AdaptedGhosttyTerminalModel";
import { buildKeyEvent, canonicalKittyPress, KITTY_REPORT_EVENT_TYPES, keyModifiers } from "@/features/terminal/ghostty/input/keyRouting";
import { KEY_MAP } from "@/features/terminal/ghostty/input/keyTable";
import { encodeTerminalPaste } from "@/features/terminal/ghostty/input/terminalInputEncoding";
import { KeyAction, type KeyEvent } from "@tyller/ghostty-core/protocol";
import { applyStickyMods, type StickyMods } from "./namedKey";

const encoder = new TextEncoder();
const MODE_BRACKETED_PASTE = 2004;

/**
 * A key press, encoded by Ghostty's own encoder. Ported from React input.ts.
 * A soft keyboard may give a key without a code. One that gives only
 * `Unidentified` sends its text by input events, see softKeyboard.ts.
 */
export function encodeKeydown(
  model: AdaptedGhosttyTerminalModel,
  event: KeyboardEvent,
  options: Partial<StickyMods> = {},
  report?: (data: KeyEvent) => void,
): Uint8Array | null {
  const key = KEY_MAP[event.code] ?? KEY_MAP[event.key];
  const { ctrl = false, alt = false, shift = false } = options;
  if (key === undefined) {
    return event.key.length === 1
      ? applyStickyMods(encoder.encode(event.key), { ctrl, alt, shift })
      : null;
  }
  const name =
    shift && event.key.length === 1 ? event.key.toUpperCase() : event.key;
  // A DOM KeyboardEvent keeps key/code/modifiers on the prototype, so a
  // spread would drop them. Copy every field the encoder reads explicitly.
  const source: KeyboardEvent = {
    ...event,
    key: name,
    code: event.code,
    altKey: event.altKey || alt,
    ctrlKey: event.ctrlKey || ctrl,
    metaKey: event.metaKey,
    shiftKey: event.shiftKey || shift,
    repeat: event.repeat,
    isComposing: event.isComposing,
    location: event.location,
    keyCode: event.keyCode,
    which: event.which,
    getModifierState: (name: string) =>
      typeof event.getModifierState === "function"
        ? event.getModifierState(name)
        : false,
  };
  const flags = model.kittyKeyboardFlags();
  const data = buildKeyEvent(
    source,
    key,
    event.repeat ? KeyAction.REPEAT : KeyAction.PRESS,
    flags,
    name.length === 1 ? name : undefined,
  );
  const encoded = model.encodeKey(data);
  if (!encoded.length) return null;
  if ((flags & KITTY_REPORT_EVENT_TYPES) && encoded[0] === 27) {
    report?.(data);
    if (!event.repeat) return canonicalKittyPress(encoded);
  }
  return encoded;
}

/** A paste as the application expects it, bracketed when it asked for that. */
export function encodePaste(
  model: AdaptedGhosttyTerminalModel,
  text: string,
): Uint8Array {
  return encoder.encode(
    encodeTerminalPaste(text, model.mode(MODE_BRACKETED_PASTE)),
  );
}

export function encodeRelease(
  model: AdaptedGhosttyTerminalModel,
  pressed: KeyEvent,
  event?: KeyboardEvent,
) {
  const flags = model.kittyKeyboardFlags();
  if (!(flags & KITTY_REPORT_EVENT_TYPES)) return null;
  return model.encodeKey({
    ...pressed,
    action: KeyAction.RELEASE,
    mods: event ? keyModifiers(event, flags) : pressed.mods,
  });
}
