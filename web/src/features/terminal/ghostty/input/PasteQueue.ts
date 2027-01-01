import { pendingNativeWrite } from "@/core/textClipboard";
import {
  MAX_QUEUED_PASTES,
  PASTE_READ_TIMEOUT_MS,
  type QueuedPaste,
} from "./inputTypes";

// A workspace upload (especially SSH) can outlive the clipboard deadline.
export const imageReads = new WeakSet<Promise<string | null>>();

/** Pastes in the order they were asked for, however long each clipboard read takes. */
export class PasteQueue {
  private readonly entries = new Set<QueuedPaste>();

  get size(): number {
    return this.entries.size;
  }

  add(entry: QueuedPaste): void {
    if (this.entries.size === MAX_QUEUED_PASTES) {
      const oldest = this.entries.values().next().value;
      if (oldest) {
        if ([...this.entries].some(item => item.dependent)) {
          this.cancel();
          entry.cancel();
          return;
        }
        this.entries.delete(oldest);
        oldest.cancel();
      }
    }
    this.entries.add(entry);
  }

  after(deliver: () => void, dependent = true): void {
    if (!this.size) { deliver(); return; }
    if (this.size >= MAX_QUEUED_PASTES) { this.cancel(); return; }
    this.add({ deliver, dependent, cancel: () => {} });
  }

  /** Queues a clipboard read; `deliver` gets null when it is cancelled or times out. */
  read(
    deliver: (text: string | null) => void,
    read: Promise<string | null>,
  ): void {
    let expire = () => {};
    const deadline = new Promise<null>((resolve) => {
      expire = () => resolve(null);
    });
    // A native copy may spend its first deadline reading the selection.
    // Allow a separate bounded interval for the clipboard write to finish.
    let timer = setTimeout(
      () => {
        if (imageReads.has(read)) timer = setTimeout(expire, 60_000);
        else expire();
      },
      pendingNativeWrite ? 2 * PASTE_READ_TIMEOUT_MS : PASTE_READ_TIMEOUT_MS,
    );
    const entry: QueuedPaste = {
      cancel: () => {
        clearTimeout(timer);
        expire();
        deliver(null);
      },
    };
    this.add(entry);
    const finish = (text: string | null) => {
      clearTimeout(timer);
      if (this.entries.has(entry)) entry.deliver = () => {
        if (text === null && (imageReads.has(read) || [...this.entries].some(item => item.dependent)))
          this.cancel();
        deliver(text);
      };
      this.drain();
    };
    void Promise.race([read, deadline])
      .catch(() => imageReads.has(read) ? null : "")
      .then(finish);
  }

  /** Delivers every paste that is ready, up to the first that is not. */
  drain(): void {
    for (const entry of this.entries) {
      if (!entry.deliver) return;
      this.entries.delete(entry);
      try {
        entry.deliver();
      } catch (error) {
        console.error("[tyller] terminal paste failed:", error);
      }
    }
  }

  cancel(): void {
    for (const entry of this.entries) entry.cancel();
    this.entries.clear();
  }
}
