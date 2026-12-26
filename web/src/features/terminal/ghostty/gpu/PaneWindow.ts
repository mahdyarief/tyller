import type { CssRect, DeviceRect } from "./paneRects";
import type { SurfaceState } from "./SurfaceState";
import { rgbToCss } from "./terminalVisuals";
import type {
  WebGpuRuntimeSurface,
  WebGpuTerminalRuntime,
} from "./WebGpuTerminalRuntime";
import type { PaneBinding } from "./windowCanvasTypes";

/** A pane's place in the window canvas, and the DOM background that covers it until it draws. */
export class PaneWindow {
  #binding: PaneBinding | null = null;
  #registered = false;
  /** The window canvas has shown this pane's first frame; until then its DOM covers the canvas. */
  #revealed = false;

  constructor(
    private readonly runtime: WebGpuTerminalRuntime,
    private readonly surface: WebGpuRuntimeSurface,
    private readonly state: SurfaceState,
    private readonly root: HTMLElement,
  ) {
    this.paintBackground();
  }

  get joined(): boolean {
    return this.#binding !== null;
  }

  join(host: HTMLElement): void {
    if (this.#registered) return;
    this.#binding = this.runtime.register(this.surface, host);
    this.#registered = true;
  }

  /** Leaves the window canvas; the canvas itself stays configured and sized for the next pane. */
  leave(): void {
    if (this.#registered) {
      this.runtime.unregister(this.surface);
      this.#registered = false;
    }
    this.#binding = null;
    this.#revealed = false;
    this.paintBackground();
  }

  rect(): DeviceRect | null {
    return this.#binding?.rect() ?? null;
  }

  setBounds(bounds: CssRect): void {
    this.#binding?.setBounds(bounds);
  }

  invalidate(): void {
    this.#binding?.invalidate();
  }

  reveal(): void {
    if (this.#revealed) return;
    this.#revealed = true;
    this.paintBackground();
  }

  /** The pane paints its own background again until the window canvas re-reveals it. */
  cover(): void {
    if (!this.#revealed) return;
    this.#revealed = false;
    this.paintBackground();
  }

  /**
   * The window canvas draws the terminal background. Until it has shown this pane's first
   * frame the pane's own DOM covers whatever the canvas still holds from another tab.
   */
  paintBackground(): void {
    this.root.style.backgroundColor = this.#revealed
      ? "transparent"
      : rgbToCss(this.state.theme.background);
  }
}
