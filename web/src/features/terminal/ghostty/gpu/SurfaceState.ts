import { terminalWindowFocused } from "@/core/renderScheduling";
import { terminalResizeInteractionActive } from "@/core/terminalResizeInteraction";
import { terminalWindowPresentation } from "@/core/windowPresentation";
import type { TerminalFontMetrics, TerminalGpuTheme } from "./terminalVisuals";

/** Where a terminal surface is and how it looks, shared by the parts that draw it. */
export class SurfaceState {
  host: HTMLElement | null = null;
  visible = true;
  focused = false;
  documentSuspended = !terminalWindowPresentation().visible;
  windowFocused = terminalWindowFocused();
  resizeInteractionActive = terminalResizeInteractionActive();

  constructor(
    public metrics: TerminalFontMetrics,
    public theme: TerminalGpuTheme,
  ) {}

  /** Attached, shown and not paused with the window. */
  get showing(): boolean {
    return this.host !== null && this.visible && !this.documentSuspended;
  }
}
