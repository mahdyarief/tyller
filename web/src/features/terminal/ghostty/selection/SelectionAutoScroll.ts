import type { TerminalSelectionControllerOptions } from "./selectionGeometry";

/** What the drag tells its auto-scroll. */
type SelectionDrag = {
  /** A pointer still holds the selection. */
  readonly active: () => boolean;
  readonly clientY: () => number;
  /** Moves the selection's focus to the cell now under the pointer. */
  readonly updateFocus: () => void;
};

/** Scrolls the viewport while a selection drag is held above or below the pane. */
export class SelectionAutoScroll {
  private frame: number | null = null;
  /** The direction whose scroll edge stopped the drag, or 0. */
  private pausedDirection = 0;

  constructor(
    private readonly options: Pick<
      TerminalSelectionControllerOptions,
      "model" | "target" | "cellSize"
    >,
    private readonly drag: SelectionDrag,
  ) {}

  /** A drag that stopped at the edge has rows to scroll again. */
  canResume(): boolean {
    return (
      this.pausedDirection !== 0 && !this.atScrollBoundary(this.pausedDirection)
    );
  }

  update(): void {
    this.pausedDirection = 0;
    const rect = this.options.target.getBoundingClientRect();
    const clientY = this.drag.clientY();
    if (clientY >= rect.top && clientY <= rect.bottom) {
      this.stop();
      return;
    }
    if (this.frame !== null) return;
    let lastFrame: number | null = null;
    let pendingRows = 0;
    const tick = (now: number) => {
      this.frame = null;
      if (!this.drag.active()) return;
      const currentRect = this.options.target.getBoundingClientRect();
      const y = this.drag.clientY();
      // Layout can move the pane back under a stationary pointer between frames.
      if (y >= currentRect.top && y <= currentRect.bottom) return;
      const overflow =
        y < currentRect.top ? y - currentRect.top : y - currentRect.bottom;
      const cellHeight = Math.max(1, this.options.cellSize().height);
      const direction = Math.sign(overflow);
      // Native scroll requests are asynchronous. Finish the drag focus on
      // the last visible row once the viewport reports the requested edge.
      if (this.atScrollBoundary(direction)) {
        this.pausedDirection = direction;
        this.drag.updateFocus();
        return;
      }
      if (pendingRows !== 0 && Math.sign(pendingRows) !== direction)
        pendingRows = 0;
      if (lastFrame === null) {
        pendingRows = direction;
      } else {
        // Scroll in rows per second and drop elapsed time after a stalled frame.
        const elapsed = Math.max(0, Math.min(50, now - lastFrame));
        const speed = Math.min(
          120,
          Math.max(15, (Math.abs(overflow) / cellHeight) * 30),
        );
        pendingRows += (direction * speed * elapsed) / 1000;
      }
      lastFrame = now;
      const rows = Math.trunc(pendingRows);
      pendingRows -= rows;
      if (rows !== 0) {
        if (!this.options.model.scrollBy(rows)) return;
        this.drag.updateFocus();
        // Scrolling can prune the selection and end the drag.
        if (!this.drag.active()) return;
      }
      this.frame = requestAnimationFrame(tick);
    };
    this.frame = requestAnimationFrame(tick);
  }

  stop(): void {
    this.pausedDirection = 0;
    if (this.frame !== null) cancelAnimationFrame(this.frame);
    this.frame = null;
  }

  private atScrollBoundary(direction: number): boolean {
    const { offset, history } = this.options.model.scrollPosition();
    return direction < 0 ? offset >= history : offset <= 0;
  }
}
