import {
  type PasteSnapshot,
  readTerminalClipboard,
} from "@/features/terminal/lib/terminalClipboard";
import { Key, KeyAction, type KeyEvent } from "@tyller/ghostty-core/protocol";
import type { GhosttyInputControllerOptions } from "./inputTypes";
import type { KeyReporter } from "./KeyReporter";
import {
  buildKeyEvent,
  canonicalKittyPress,
  KITTY_REPORT_EVENT_TYPES,
  type KeyRoute,
  keyModifiers,
} from "./keyRouting";
import type { PasteQueue } from "./PasteQueue";

/** A press waiting on the clipboard: the key may be released before the read ends. */
type WaitingPress = { released: boolean; mods?: KeyEvent["mods"] };

/**
 * The paste key. Ctrl+V is also a key: an application that reads the clipboard itself (an
 * image paste) gets it when there is no text to paste.
 */
export class ClipboardPasteKey {
  private readonly waiting = new Map<string, WaitingPress>();
  private disposed = false;

  constructor(
    private readonly options: GhosttyInputControllerOptions,
    private readonly pastes: PasteQueue,
    private readonly keys: KeyReporter,
    private readonly deliver: (text: string) => void,
    private readonly paste: (text: PasteSnapshot) => void,
  ) {}

  press(
    event: KeyboardEvent,
    route: Extract<KeyRoute, { kind: "paste" }>,
  ): void {
    const { code } = event;
    // A repeat must not replace the pending press that the next keyup releases.
    if (event.repeat && this.waiting.has(code)) return;
    const read = readTerminalClipboard();
    if (this.options.onPaste?.(read)) return;
    const { model } = this.options;
    const flags = this.kittyFlags();
    const data = route.forwardKeyWhenEmpty
      ? buildKeyEvent(event, Key.V, KeyAction.PRESS, flags)
      : null;
    const encoded = data && !model.nativeInput ? model.encodeKey(data) : null;
    const waiting: WaitingPress = { released: false };
    if (data) this.waiting.set(code, waiting);
    this.pastes.read((text) => {
      if (this.waiting.get(code) === waiting) this.waiting.delete(code);
      if (this.disposed || text === null) return;
      if (text) {
        this.deliver(text);
        return;
      }
      if (this.pasteImage(event)) return;
      if (data && model.nativeInput) this.sendNative(code, data, waiting);
      else if (data && encoded && encoded.byteLength > 0)
        this.sendEncoded(code, data, encoded, flags, waiting);
    }, read);
  }

  /** The key went up while its clipboard read was still running. */
  released(event: KeyboardEvent): void {
    const waiting = this.waiting.get(event.code);
    if (!waiting || waiting.released) return;
    waiting.released = true;
    waiting.mods = keyModifiers(event, this.kittyFlags());
  }

  releaseAll(): void {
    for (const waiting of this.waiting.values()) waiting.released = true;
  }

  dispose(): void {
    this.disposed = true;
    this.waiting.clear();
  }

  /** Tyller image paste: save a clipboard image unless an agent reads it itself. */
  private pasteImage(event: KeyboardEvent): boolean {
    if (
      this.options.agentActive?.() ||
      !this.options.onPasteImage ||
      !("clipboardData" in event) ||
      ![...((event as ClipboardEvent).clipboardData?.items ?? [])].some(
        (item) => item.type.startsWith("image/"),
      )
    )
      return false;
    const image = this.options.onPasteImage();
    if (!image) return false;
    void image.then(
      (pasted) => {
        if (pasted && !this.disposed) this.paste(pasted);
      },
      () => {},
    );
    return true;
  }

  private sendNative(
    code: string,
    data: KeyEvent,
    waiting: WaitingPress,
  ): void {
    const { model } = this.options;
    // The native encoder sees the mode at delivery, after the clipboard
    // read. It suppresses releases for presses it encoded as plain text.
    if (!model.nativeInput?.({ kind: "key", ...data })) return;
    if (waiting.released)
      model.nativeInput({
        kind: "key",
        ...data,
        action: KeyAction.RELEASE,
        mods: waiting.mods ?? data.mods,
      });
    else this.keys.notePressed(code, data);
  }

  private sendEncoded(
    code: string,
    data: KeyEvent,
    encoded: Uint8Array,
    flags: number,
    waiting: WaitingPress,
  ): void {
    this.options.onData(
      (flags & KITTY_REPORT_EVENT_TYPES) !== 0
        ? canonicalKittyPress(encoded)
        : encoded,
    );
    // A press that went out as plain text has no release to report.
    if (this.disposed || encoded[0] !== 0x1b) return;
    if (!waiting.released) {
      this.keys.notePressed(code, data);
      return;
    }
    const release = this.options.model.encodeKey({
      ...data,
      action: KeyAction.RELEASE,
      mods: waiting.mods ?? data.mods,
    });
    if (release.byteLength > 0) this.options.onData(release);
  }

  private kittyFlags(): number {
    return this.options.model.kittyKeyboardFlags?.() ?? 0;
  }
}
