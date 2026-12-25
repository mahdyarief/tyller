import { terminalWindowPresentation } from "@/core/windowPresentation";
import { CURSOR_BLINK_MS, TEXT_BLINK_MS } from "./webGpuSurfaceDom";

export interface WebGpuBlinkHost {
  readonly isWindowFocused: () => boolean;
  readonly isDocumentSuspended: () => boolean;
  readonly isFocused: () => boolean;
  readonly isVisible: () => boolean;
  readonly isAttached: () => boolean;
  readonly schedule: () => void;
}

export class WebGpuSurfaceBlink {
  nativeCursorVisible = false;
  cursorVisible = true;
  cursorEnabled = true;
  cursorBlinking: boolean;
  textBlinkVisible = true;
  blinkingCells = 0;
  #cursorTimer: number | null = null;
  #textBlinkTimer: number | null = null;

  constructor(
    cursorBlinking: boolean,
    private readonly host: WebGpuBlinkHost,
  ) {
    this.cursorBlinking = cursorBlinking;
  }

  armCursorBlink(): void {
    if (
      !this.cursorEnabled ||
      !this.nativeCursorVisible ||
      !this.host.isWindowFocused() ||
      this.host.isDocumentSuspended() ||
      !this.cursorBlinking ||
      !this.host.isFocused() ||
      !this.host.isVisible() ||
      !this.host.isAttached() ||
      !terminalWindowPresentation().visible
    ) {
      this.clearCursorTimer();
      return;
    }
    if (this.#cursorTimer !== null) return;
    this.#cursorTimer = window.setTimeout(() => {
      this.#cursorTimer = null;
      this.cursorVisible = !this.cursorVisible;
      this.host.schedule();
      this.armCursorBlink();
    }, CURSOR_BLINK_MS);
  }

  clearCursorTimer(): void {
    if (this.#cursorTimer !== null) window.clearTimeout(this.#cursorTimer);
    this.#cursorTimer = null;
  }

  syncTextBlink(): void {
    if (
      this.blinkingCells === 0 ||
      !this.host.isWindowFocused() ||
      this.host.isDocumentSuspended() ||
      !this.host.isVisible() ||
      !this.host.isAttached() ||
      !terminalWindowPresentation().visible
    ) {
      this.clearTextBlinkTimer();
      this.textBlinkVisible = true;
      return;
    }
    if (this.#textBlinkTimer !== null) return;
    this.#textBlinkTimer = window.setTimeout(() => {
      this.#textBlinkTimer = null;
      this.textBlinkVisible = !this.textBlinkVisible;
      this.host.schedule();
      this.syncTextBlink();
    }, TEXT_BLINK_MS);
  }

  clearTextBlinkTimer(): void {
    if (this.#textBlinkTimer !== null) window.clearTimeout(this.#textBlinkTimer);
    this.#textBlinkTimer = null;
  }

  clearAll(): void {
    this.clearCursorTimer();
    this.clearTextBlinkTimer();
  }
}
