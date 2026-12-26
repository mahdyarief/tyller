import { HIDE_DELAY_MS } from "./windowCanvasTypes";

/** Shows the window canvas with its first frame and hides it once it stays empty. */
export class WindowCanvasVisibility {
  readonly #canvas: HTMLCanvasElement;
  readonly #empty: () => boolean;
  #shown = false;
  #hideTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(canvas: HTMLCanvasElement, empty: () => boolean) {
    this.#canvas = canvas;
    this.#empty = empty;
  }

  show(): void {
    if (this.#hideTimer !== null) clearTimeout(this.#hideTimer);
    this.#hideTimer = null;
    if (this.#shown) return;
    this.#shown = true;
    this.#canvas.style.visibility = "visible";
  }

  /**
   * Hides the canvas once no pane has used it for a moment. A tab switch removes the old panes
   * just before the new ones join, and toggling the visibility of a presented WebGPU canvas
   * makes the engine rebuild its layer, so a switch must not toggle it.
   */
  hideSoon(): void {
    if (!this.#shown || this.#hideTimer !== null) return;
    this.#hideTimer = setTimeout(() => {
      this.#hideTimer = null;
      if (!this.#empty()) return;
      this.#shown = false;
      this.#canvas.style.visibility = "hidden";
    }, HIDE_DELAY_MS);
  }

  dispose(): void {
    if (this.#hideTimer !== null) clearTimeout(this.#hideTimer);
  }
}
