import {
  type Key,
  KeyAction,
  type KeyEvent,
} from "@tyller/ghostty-core/protocol";
import { consume, type GhosttyInputControllerOptions } from "./inputTypes";
import {
  buildKeyEvent,
  canonicalKittyPress,
  ignoredForIme,
  isLayoutKey,
  KITTY_REPORT_EVENT_TYPES,
  type KeyContext,
  keyModifiers,
} from "./keyRouting";
import type { PasteQueue } from "./PasteQueue";

/**
 * Sends key presses to the program and remembers the ones it saw go down, so that each gets
 * its release.
 */
export class KeyReporter {
  private readonly pressed = new Map<string, KeyEvent>();
  private disposed = false;

  constructor(
    private readonly options: GhosttyInputControllerOptions,
    private readonly context: KeyContext,
    private readonly pastes: PasteQueue,
  ) {}

  /** The program saw this key go down outside a keydown (a paste key with nothing to paste). */
  notePressed(code: string, key: KeyEvent): void {
    this.pressed.set(code, key);
  }

  sendNativeKeyDown(
    event: KeyboardEvent,
    key: Key,
    utf8?: string,
    fallback?: string,
  ): boolean {
    const model = this.options.model;
    if (!model.nativeInput) return false;
    const action = event.repeat ? KeyAction.REPEAT : KeyAction.PRESS;
    const data = buildKeyEvent(
      event,
      key,
      action,
      this.context.kittyFlags(),
      utf8,
    );
    model.scrollToBottom();
    if (!model.nativeInput({ kind: "key", ...data, fallback })) return true;
    this.cancelPastesOnInterrupt(event);
    if (this.context.kittyFlags() & KITTY_REPORT_EVENT_TYPES)
      this.pressed.set(event.code, data);
    return true;
  }

  encodeKeyDown(event: KeyboardEvent, key: Key, utf8?: string): Uint8Array {
    const flags = this.context.kittyFlags();
    const action = event.repeat ? KeyAction.REPEAT : KeyAction.PRESS;
    const data = buildKeyEvent(event, key, action, flags, utf8);
    let encoded = this.options.model.encodeKey(data);
    if (encoded.byteLength === 0) return encoded;
    // A press that went out as plain text has no release to report.
    if (encoded[0] === 0x1b) this.pressed.set(event.code, data);
    if (action === KeyAction.PRESS && (flags & KITTY_REPORT_EVENT_TYPES) !== 0)
      encoded = canonicalKittyPress(encoded);
    return encoded;
  }

  cancelPastesOnInterrupt(event: KeyboardEvent, encoded?: Uint8Array): void {
    if (this.pastes.size === 0) return;
    if (encoded?.byteLength === 1) {
      if (encoded[0] === 3) this.pastes.cancel();
      return;
    }
    // Native input is encoded in the PTY. Legacy Ctrl falls back to the
    // physical key on non-Latin layouts, while Kitty reports the character.
    if (
      event.ctrlKey &&
      !event.shiftKey &&
      !event.altKey &&
      !event.metaKey &&
      (this.context.kittyFlags() === 0
        ? isLayoutKey(event, "c")
        : event.key.toLowerCase() === "c")
    )
      this.pastes.cancel();
  }

  handleKeyUp(event: KeyboardEvent): void {
    const pressed = this.pressed.get(event.code);
    if (!pressed) return;
    this.pressed.delete(event.code);
    // The IME may own this keyup, but the application already saw the press.
    const handled = ignoredForIme(event, this.context);
    const { model } = this.options;
    const release = {
      ...pressed,
      action: KeyAction.RELEASE,
      mods: keyModifiers(event, this.context.kittyFlags()),
    };
    if (model.nativeInput) {
      model.nativeInput({ kind: "key", ...release });
      if (!handled) consume(event);
      return;
    }
    const encoded = model.encodeKey(release);
    if (encoded.byteLength > 0) {
      if (!handled) consume(event);
      this.options.onData(encoded);
    }
  }

  /** Applications that track key events must not see a key stay down. */
  releaseAll(): void {
    if (this.pressed.size === 0) return;
    const { model } = this.options;
    const reports =
      !!model.nativeInput ||
      (this.context.kittyFlags() & KITTY_REPORT_EVENT_TYPES) !== 0;
    const pressed = [...this.pressed.values()];
    this.pressed.clear();
    if (!reports || this.disposed) return;
    for (const key of pressed) {
      if (model.nativeInput) {
        model.nativeInput({ kind: "key", ...key, action: KeyAction.RELEASE });
        continue;
      }
      const encoded = model.encodeKey({ ...key, action: KeyAction.RELEASE });
      if (encoded.byteLength > 0) this.options.onData(encoded);
    }
  }

  dispose(): void {
    this.disposed = true;
    this.pressed.clear();
  }
}
