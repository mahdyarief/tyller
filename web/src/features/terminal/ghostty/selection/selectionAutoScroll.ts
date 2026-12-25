import type { GhosttyTerminalModelApi } from "../GhosttyTerminalModel";

export class SelectionAutoScroller {
  private autoScrollFrame: number | null = null;
  pausedDirection = 0;

  constructor(
    private readonly target: HTMLElement,
    private readonly model: GhosttyTerminalModelApi,
    private readonly cellSize: () => { readonly width: number; readonly height: number },
    private readonly isDragging: () => boolean,
    private readonly getPointer: () => { readonly x: number; readonly y: number },
    private readonly isRectangular: () => boolean,
    private readonly onTickFocus: (event: { clientX: number; clientY: number; altKey: boolean }) => void,
  ) {}

  atScrollBoundary(direction: number): boolean {
    const { offset, history } = this.model.scrollPosition();
    return direction < 0 ? offset >= history : offset <= 0;
  }

  update(): void {
    this.pausedDirection = 0;
    const rect = this.target.getBoundingClientRect();
    const pointer = this.getPointer();
    if (pointer.y >= rect.top && pointer.y <= rect.bottom) { this.stop(); return; }
    if (this.autoScrollFrame !== null) return;
    let lastFrame: number | null = null;
    let pendingRows = 0;
    const tick = (now: number) => {
      this.autoScrollFrame = null;
      if (!this.isDragging()) return;
      const currentRect = this.target.getBoundingClientRect();
      const currentPointer = this.getPointer();
      if (currentPointer.y >= currentRect.top && currentPointer.y <= currentRect.bottom) return;
      const overflow = currentPointer.y < currentRect.top ? currentPointer.y - currentRect.top : currentPointer.y - currentRect.bottom;
      const cellHeight = Math.max(1, this.cellSize().height);
      const direction = Math.sign(overflow);
      if (this.atScrollBoundary(direction)) {
        this.pausedDirection = direction;
        this.onTickFocus({ clientX: currentPointer.x, clientY: currentPointer.y, altKey: this.isRectangular() });
        return;
      }
      if (pendingRows !== 0 && Math.sign(pendingRows) !== direction) pendingRows = 0;
      if (lastFrame === null) pendingRows = direction;
      else {
        const elapsed = Math.max(0, Math.min(50, now - lastFrame));
        const speed = Math.min(120, Math.max(15, (Math.abs(overflow) / cellHeight) * 30));
        pendingRows += (direction * speed * elapsed) / 1000;
      }
      lastFrame = now;
      const rows = Math.trunc(pendingRows);
      pendingRows -= rows;
      if (rows !== 0) {
        if (!this.model.scrollBy(rows)) return;
        this.onTickFocus({ clientX: currentPointer.x, clientY: currentPointer.y, altKey: this.isRectangular() });
        if (!this.isDragging()) return;
      }
      this.autoScrollFrame = requestAnimationFrame(tick);
    };
    this.autoScrollFrame = requestAnimationFrame(tick);
  }

  stop(): void {
    this.pausedDirection = 0;
    if (this.autoScrollFrame !== null) cancelAnimationFrame(this.autoScrollFrame);
    this.autoScrollFrame = null;
  }
}
