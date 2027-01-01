import { terminalWindowPresentation } from "@/core/windowPresentation";
import type { SurfaceState } from "./SurfaceState";

const CURSOR_BLINK_MS = 600;
const TEXT_BLINK_MS = 600;

/** The blink phases of a surface's cursor and of its blinking text, and their timers. */
export class SurfaceBlink {
  cursorVisible = true;
  cursorEnabled = true;
  /** The program shows a cursor and it lies inside the grid. */
  nativeCursorVisible = false;
  textVisible = true;
  hasBlinkingText = false;
  private cursorTimer: number | null = null;
  private textTimer: number | null = null;

  /** `showHiddenText`: text that stops blinking because the surface is hidden shows again. */
  constructor(
    private readonly state: Pick<SurfaceState, "focused" | "windowFocused" | "documentSuspended" | "showing">,
    public cursorBlinking: boolean,
    private readonly showHiddenText: boolean,
    private readonly schedule: () => void,
  ) {}

  /** Shows the cursor and starts its phase over. */
  showCursor(): void {
    this.cursorVisible = true;
    this.armCursor();
    this.schedule();
  }

  handleWindowFocus(focused: boolean): void {
    this.state.windowFocused = focused;
    const wasVisible = this.cursorVisible;
    const textWasVisible = this.textVisible;
    this.cursorVisible = true;
    this.armCursor();
    this.syncText();
    if ((!wasVisible && this.nativeCursorVisible) || !textWasVisible)
      this.schedule();
  }

  armCursor(): void {
    if (
      !this.cursorEnabled ||
      !this.nativeCursorVisible ||
      !this.cursorBlinking ||
      !this.state.focused ||
      !this.canBlink()
    ) {
      this.clearCursor();
      return;
    }
    if (this.cursorTimer !== null) return;
    this.cursorTimer = window.setTimeout(() => {
      this.cursorTimer = null;
      this.cursorVisible = !this.cursorVisible;
      this.schedule();
      this.armCursor();
    }, CURSOR_BLINK_MS);
  }

  syncText(): void {
    if (
      !this.hasBlinkingText ||
      !this.state.windowFocused ||
      this.state.documentSuspended ||
      (this.showHiddenText && !this.canBlink())
    ) {
      this.clearText();
      this.textVisible = true;
      return;
    }
    if (this.textTimer !== null || !this.canBlink()) return;
    this.textTimer = window.setTimeout(() => {
      this.textTimer = null;
      this.textVisible = !this.textVisible;
      this.schedule();
      this.syncText();
    }, TEXT_BLINK_MS);
  }

  /** Cancels both timers; the phases stay as they are. */
  clear(): void {
    this.clearCursor();
    this.clearText();
  }

  private canBlink(): boolean {
    return (
      this.state.windowFocused &&
      this.state.showing &&
      terminalWindowPresentation().visible
    );
  }

  private clearCursor(): void {
    if (this.cursorTimer !== null) window.clearTimeout(this.cursorTimer);
    this.cursorTimer = null;
  }

  private clearText(): void {
    if (this.textTimer !== null) window.clearTimeout(this.textTimer);
    this.textTimer = null;
  }
}
