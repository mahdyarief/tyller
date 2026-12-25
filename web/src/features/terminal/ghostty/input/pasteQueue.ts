import { pendingNativeWrite } from "@/core/textClipboard";
import { type PasteSnapshot, readTerminalClipboard } from "@/features/terminal/lib/terminalClipboard";
import { Key, KeyAction, type KeyEvent } from "@tyller/ghostty-core/protocol";
import type { GhosttyTerminalModelApi } from "../GhosttyTerminalModel";
import { buildKeyEvent, canonicalKittyPress, isLayoutKey, KITTY_REPORT_EVENT_TYPES, type KeyRoute } from "./keyRouting";
import { encodeTerminalPaste } from "./terminalInputEncoding";
import { MAX_QUEUED_PASTES, PASTE_READ_TIMEOUT_MS, type QueuedPaste } from "./inputTypes";

export interface PasteQueueHost {
  readonly model: GhosttyTerminalModelApi;
  readonly pressedKeys: Map<string, KeyEvent>;
  readonly isDisposed: () => boolean;
  readonly kittyFlags: () => number;
  readonly onData: (bytes: Uint8Array, paste?: boolean) => void;
  readonly onPaste?: (text: PasteSnapshot) => boolean;
  readonly onPasteImage?: () => Promise<string | null>;
  readonly agentActive?: () => boolean;
  readonly emitText: (data: string, source: "paste", deduplicate: boolean) => void;
  readonly clearLastData: () => void;
  readonly resetNativeSelection: () => void;
}

export class TerminalPasteQueue {
  /** Ctrl+V presses waiting on the clipboard: the key may be released before the read ends. */
  readonly pasteKeys = new Map<string, { released: boolean; mods?: KeyEvent["mods"] }>();
  private readonly queue = new Set<QueuedPaste>();

  constructor(private readonly host: PasteQueueHost) {}

  paste(text: PasteSnapshot): void {
    if (this.host.isDisposed() || !text) return;
    this.host.clearLastData();
    this.host.resetNativeSelection();
    if (this.host.onPaste?.(text)) return;
    if (!this.deferPaste(text, this.deliverPaste) && typeof text === "string") this.deliverPaste(text);
  }

  deferPaste(text: PasteSnapshot, insert: (value: string) => void): boolean {
    if (typeof text !== "string") {
      this.readPaste((fresh) => { if (fresh) insert(fresh); }, text);
      return true;
    }
    if (this.queue.size === 0) return false;
    this.enqueue({ deliver: () => insert(text), cancel: () => {} });
    this.drain();
    return true;
  }

  readonly deliverPaste = (text: string): void => {
    if (this.host.model.nativeInput) {
      this.host.model.scrollToBottom();
      this.host.model.nativeInput({ kind: "paste", text });
      return;
    }
    this.host.emitText(encodeTerminalPaste(text, this.host.model.modes().bracketedPaste), "paste", false);
  };

  pasteFromClipboard(event: KeyboardEvent, route: Extract<KeyRoute, { kind: "paste" }>): void {
    const { code } = event;
    if (event.repeat && this.pasteKeys.has(code)) return;
    const read = readTerminalClipboard();
    if (this.host.onPaste?.(read)) return;
    const flags = this.host.kittyFlags();
    const data = route.forwardKeyWhenEmpty ? buildKeyEvent(event, Key.V, KeyAction.PRESS, flags) : null;
    const encoded = data && !this.host.model.nativeInput ? this.host.model.encodeKey(data) : null;
    const waiting: { released: boolean; mods?: KeyEvent["mods"] } = { released: false };
    if (data) this.pasteKeys.set(code, waiting);
    this.readPaste((text) => {
      if (this.pasteKeys.get(code) === waiting) this.pasteKeys.delete(code);
      if (this.host.isDisposed() || text === null) return;
      if (text) { this.deliverPaste(text); return; }
      if (
        !this.host.agentActive?.() && this.host.onPasteImage && "clipboardData" in event &&
        [...(((event as ClipboardEvent).clipboardData?.items) ?? [])].some((item) => item.type.startsWith("image/"))
      ) {
        const image = this.host.onPasteImage();
        if (image) {
          void image.then((pasted) => { if (pasted && !this.host.isDisposed()) this.paste(pasted); }, () => {});
          return;
        }
      }
      if (data && this.host.model.nativeInput) {
        const accepted = this.host.model.nativeInput({ kind: "key", ...data });
        if (!accepted) return;
        if (waiting.released) {
          this.host.model.nativeInput({ kind: "key", ...data, action: KeyAction.RELEASE, mods: waiting.mods ?? data.mods });
        } else this.host.pressedKeys.set(code, data);
        return;
      }
      if (!data || !encoded || encoded.byteLength === 0) return;
      this.host.onData((flags & KITTY_REPORT_EVENT_TYPES) !== 0 ? canonicalKittyPress(encoded) : encoded);
      if (this.host.isDisposed() || encoded[0] !== 0x1b) return;
      if (!waiting.released) { this.host.pressedKeys.set(code, data); return; }
      const release = this.host.model.encodeKey({ ...data, action: KeyAction.RELEASE, mods: waiting.mods ?? data.mods });
      if (release.byteLength > 0) this.host.onData(release);
    }, read);
  }

  cancelOnInterrupt(event: KeyboardEvent, encoded?: Uint8Array): void {
    if (this.queue.size === 0) return;
    if (encoded?.byteLength === 1) { if (encoded[0] === 3) this.cancelAll(); return; }
    if (
      event.ctrlKey && !event.shiftKey && !event.altKey && !event.metaKey &&
      (this.host.kittyFlags() === 0 ? isLayoutKey(event, "c") : event.key.toLowerCase() === "c")
    ) this.cancelAll();
  }

  cancelAll(): void {
    for (const entry of this.queue) entry.cancel();
    this.queue.clear();
  }

  dispose(): void {
    this.cancelAll();
    this.pasteKeys.clear();
  }

  private enqueue(entry: QueuedPaste): void {
    if (this.queue.size === MAX_QUEUED_PASTES) {
      const oldest = this.queue.values().next().value;
      if (oldest) { this.queue.delete(oldest); oldest.cancel(); }
    }
    this.queue.add(entry);
  }

  private readPaste(deliver: (text: string | null) => void, read: Promise<string | null>): void {
    let expire = () => {};
    const deadline = new Promise<null>((resolve) => { expire = () => resolve(null); });
    const timer = setTimeout(expire, pendingNativeWrite ? 2 * PASTE_READ_TIMEOUT_MS : PASTE_READ_TIMEOUT_MS);
    const entry: QueuedPaste = { cancel: () => { clearTimeout(timer); expire(); deliver(null); } };
    this.enqueue(entry);
    const finish = (text: string | null) => {
      clearTimeout(timer);
      if (this.queue.has(entry)) entry.deliver = () => deliver(text);
      this.drain();
    };
    void Promise.race([read, deadline]).catch(() => "").then(finish);
  }

  private drain(): void {
    for (const entry of this.queue) {
      if (!entry.deliver) return;
      this.queue.delete(entry);
      try { entry.deliver(); } catch (error) { console.error("[tyller] terminal paste failed:", error); }
    }
  }
}
