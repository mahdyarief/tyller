import type { RowKeyCode } from "./namedKey";

/** What a key pressed in the typing area does. Ported from React composer.ts. */
export type ComposerAction =
  | { kind: "submit" }
  | { kind: "key"; code: RowKeyCode }
  | { kind: "char"; char: string }
  | null;

const PASS_THROUGH: Record<string, RowKeyCode> = {
  Escape: "Escape",
  Tab: "Tab",
  ArrowUp: "ArrowUp",
  ArrowDown: "ArrowDown",
  ArrowLeft: "ArrowLeft",
  ArrowRight: "ArrowRight",
  Backspace: "Backspace",
};

export type ComposerKey = {
  key: string;
  shiftKey: boolean;
  composing: boolean;
};

export function composerKeyAction(
  event: ComposerKey,
  text: string,
  latched: boolean,
): ComposerAction {
  if (event.composing) return null;
  if (event.key === "Enter") return event.shiftKey ? null : { kind: "submit" };
  if (text.length > 0) return null;
  if (latched && event.key.length === 1) {
    return { kind: "char", char: event.key };
  }
  const code = PASS_THROUGH[event.key];
  return code ? { kind: "key", code } : null;
}
