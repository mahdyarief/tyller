import type {
  GhosttyTerminalModelApi,
  TerminalBufferPoint,
  TerminalBufferSelection,
} from "../GhosttyTerminalModel";

type SelectionMode = "character" | "word" | "line";
const MOUSE_DRAG_THRESHOLD_PX = 3;
const TOUCH_MOVE_THRESHOLD_PX = 10;
const TOUCH_LONG_PRESS_MS = 500;

// Link activation needs this even when the pointer event is replayed later.
export const selectionChangedByPointer = new WeakSet<Event>();

export type TerminalSelectionBounds = {
  readonly startLine: number;
  readonly startColumn: number;
  readonly endLine: number;
  readonly endColumn: number;
  readonly left: number;
  readonly right: number;
  readonly rectangular: boolean;
};

export type TerminalSelectionControllerOptions = {
  readonly model: GhosttyTerminalModelApi;
  readonly target: HTMLElement;
  readonly cellSize: () => { readonly width: number; readonly height: number };
  /**
   * CSS pixels the drawn grid is moved up inside the target (a pane shorter than its grid
   * during a resize gesture, see `WebGpuTerminalSurface.gridShiftY`); zero when absent.
   */
  readonly gridShiftY?: () => number;
  readonly shouldIgnoreTarget: (target: EventTarget | null) => boolean;
  readonly onChange: () => void;
  /**
   * Select on a plain drag even while the program tracks the mouse. The web
   * terminal sends no mouse reports, so its drag has no other use; the desktop
   * keeps Shift+drag.
   */
  readonly selectWhileMouseTracking?: boolean;
  /**
   * Touch: a long press selects the word under the finger; a swipe, a pinch
   * and a tap keep their usual behavior.
   */
  readonly touchSelection?: boolean;
  readonly touchLongPressMs?: number;
  /** The selection claimed the pointer: focus the input and activate the pane. */
  readonly onSelectionPress?: () => void;
};

type TouchPress = {
  readonly pointerId: number;
  readonly x: number;
  readonly y: number;
  readonly timer: ReturnType<typeof setTimeout>;
};

export class TerminalSelectionController {
  private selection: TerminalBufferSelection | null = null;
  private anchorRange: { readonly start: number; readonly end: number } | null =
    null;
  private mode: SelectionMode = "character";
  private pointerId: number | null = null;
  private mousePress: { x: number; y: number } | null = null;
  private meaningful = false;
  private lastClientX = 0;
  private lastClientY = 0;
  private autoScrollFrame: number | null = null;
  private touchPress: TouchPress | null = null;
  private touchActive = false;
  private suppressTouchMenu = false;
  private pausedDirection = 0;
  private disposed = false;

  constructor(private readonly options: TerminalSelectionControllerOptions) {
    this.selection = options.model.trackedSelection?.() ?? null;
    this.meaningful = this.selection !== null;
    options.target.addEventListener("pointerdown", this.handlePointerDown);
    options.target.addEventListener("mousedown", this.handleMouseDown);
    options.target.addEventListener("pointermove", this.handlePointerMove);
    options.target.addEventListener("pointerup", this.handlePointerUp);
    options.target.addEventListener("pointercancel", this.handleLostCapture);
    options.target.addEventListener(
      "lostpointercapture",
      this.handleLostCapture,
    );
    if (options.touchSelection)
      options.target.addEventListener("contextmenu", this.handleContextMenu);
  }

  get value(): TerminalBufferSelection | null {
    return this.meaningful ? this.selection : null;
  }

  text(): string | null {
    const selection = this.value;
    if (!selection) return null;
    const value = this.options.model.selectionText(selection);
    return value === "" ? null : value;
  }

  textAsync(): Promise<string> | null {
    const selection = this.value;
    return selection
      ? (this.options.model.selectionTextAsync?.(selection) ?? null)
      : null;
  }

  contains(line: number, column: number): boolean {
    const bounds = this.normalizedBounds();
    return bounds ? selectionBoundsContain(bounds, line, column) : false;
  }

  normalizedBounds(): TerminalSelectionBounds | null {
    const selection = this.value;
    return selection ? normalizeSelectionBounds(selection) : null;
  }

  reconcile(): boolean {
    const tracked = this.options.model.trackedSelection?.();
    // A native scroll sent before a reversal can move a stationary drag off the edge.
    if (
      this.pausedDirection &&
      tracked !== null &&
      !this.atScrollBoundary(this.pausedDirection)
    ) {
      this.updateAutoScroll();
    }
    if (tracked === undefined || selectionsEqual(this.selection, tracked)) {
      return false;
    }
    this.selection = tracked;
    this.meaningful =
      tracked !== null && (this.meaningful || this.pointerId === null);
    if (tracked && this.pointerId !== null) {
      this.anchorRange = this.rangeForPoint(tracked.anchor, this.mode);
    }
    if (!tracked) {
      this.anchorRange = null;
      if (this.pointerId === null) this.stopAutoScroll();
      else this.suspend();
    }
    this.options.onChange();
    return true;
  }

  clear(): boolean {
    this.cancelTouchPress();
    this.touchActive = false;
    if (!this.selection && !this.meaningful) return false;
    this.selection = null;
    this.anchorRange = null;
    this.meaningful = false;
    this.stopAutoScroll();
    this.options.model.setSelection?.(null);
    this.options.onChange();
    return true;
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.cancelTouchPress();
    this.touchActive = false;
    this.suppressTouchMenu = false;
    this.suspend();
    const { target } = this.options;
    target.removeEventListener("pointerdown", this.handlePointerDown);
    target.removeEventListener("mousedown", this.handleMouseDown);
    target.removeEventListener("pointermove", this.handlePointerMove);
    target.removeEventListener("pointerup", this.handlePointerUp);
    target.removeEventListener("pointercancel", this.handleLostCapture);
    target.removeEventListener("lostpointercapture", this.handleLostCapture);
    if (this.options.touchSelection)
      target.removeEventListener("contextmenu", this.handleContextMenu);
  }

  readonly suspend = (): void => {
    window.removeEventListener("blur", this.suspend);
    this.cancelTouchPress();
    this.touchActive = false;
    this.stopAutoScroll();
    const { target } = this.options;
    const pointerId = this.pointerId;
    this.pointerId = null;
    this.mousePress = null;
    if (!this.meaningful && this.selection) {
      this.selection = null;
      this.anchorRange = null;
      // Output can have pruned the range already: do not clear it again.
      if (this.options.model.trackedSelection?.() !== null)
        this.options.model.setSelection?.(null);
      this.options.onChange();
    }
    if (pointerId !== null && target.hasPointerCapture?.(pointerId)) {
      target.releasePointerCapture?.(pointerId);
    }
  };

  /** True while a long press has started selecting and the finger is down. */
  isTouchSelecting(): boolean {
    return this.touchActive;
  }

  private readonly handleContextMenu = (event: MouseEvent): void => {
    if (!this.suppressTouchMenu) return;
    this.suppressTouchMenu = false;
    event.preventDefault();
    event.stopPropagation();
  };

  private readonly handleLostCapture = (event: PointerEvent): void => {
    if (this.touchPress?.pointerId === event.pointerId) {
      this.cancelTouchPress();
      return;
    }
    if (event.pointerId === this.pointerId) this.suspend();
  };

  private handleTouchDown(event: PointerEvent): void {
    this.suppressTouchMenu = false;
    if (this.touchPress) {
      // A second finger is a pinch, not a selection.
      this.cancelTouchPress();
      if (this.touchActive) this.suspend();
      return;
    }
    // A pinch ends a selection gesture the first finger started.
    if (this.touchActive) this.suspend();
    if (
      event.defaultPrevented ||
      event.button !== 0 ||
      this.pointerId !== null ||
      this.options.shouldIgnoreTarget(event.target)
    ) {
      return;
    }
    const pointerId = event.pointerId;
    const timer = setTimeout(
      () => this.beginTouchSelection(pointerId),
      this.options.touchLongPressMs ?? TOUCH_LONG_PRESS_MS,
    );
    this.touchPress = {
      pointerId,
      x: event.clientX,
      y: event.clientY,
      timer,
    };
  }

  private beginTouchSelection(pointerId: number): void {
    const press = this.touchPress;
    if (this.disposed || !press || press.pointerId !== pointerId) return;
    this.touchPress = null;
    if (this.pointerId !== null) return;
    const point = this.pointFromClient(press.x, press.y, true);
    if (!point) return;
    this.mode = "word";
    const anchorRange = this.rangeForPoint(point, "word");
    const selection = selectionForRanges(
      point,
      point,
      anchorRange,
      anchorRange,
      false,
    );
    // An empty word or blank space is not a selection: keep the native menu.
    const previous = this.selection;
    this.options.model.setSelection?.(selection);
    const text = this.options.model.selectionText(selection);
    if (!text || text.trim() === "") {
      this.options.model.setSelection?.(this.meaningful ? previous : null);
      return;
    }
    this.pointerId = pointerId;
    this.mousePress = null;
    this.anchorRange = anchorRange;
    this.selection = selection;
    this.meaningful = true;
    this.touchActive = true;
    this.suppressTouchMenu = true;
    this.lastClientX = press.x;
    this.lastClientY = press.y;
    this.options.target.setPointerCapture?.(pointerId);
    this.commitSelection();
    this.options.onChange();
  }

  private cancelTouchPress(): void {
    if (!this.touchPress) return;
    clearTimeout(this.touchPress.timer);
    this.touchPress = null;
  }

  private readonly handlePointerDown = (event: PointerEvent): void => {
    if (event.pointerType !== "touch") this.suppressTouchMenu = false;
    if (event.pointerType === "touch" && this.options.touchSelection) {
      this.handleTouchDown(event);
      return;
    }
    if (
      !shouldStartTerminalSelection(
        event,
        this.options.shouldIgnoreTarget,
        this.options.model.modes().mouseTracking,
        this.options.selectWhileMouseTracking === true,
      )
    ) {
      return;
    }

    if (this.pointerId !== null && event.pointerId !== this.pointerId) {
      // Suppress a compatibility mousedown that could change the selection mode.
      event.preventDefault();
      return;
    }

    const point = this.pointFromEvent(event);
    if (!point) return;
    // Canceling mouse pointerdown would suppress the native click count.
    if (event.pointerType !== "mouse") event.preventDefault();
    event.stopPropagation();
    this.options.onSelectionPress?.();
    this.pointerId = event.pointerId;
    this.mousePress =
      event.pointerType === "mouse"
        ? { x: event.clientX, y: event.clientY }
        : null;
    this.options.target.setPointerCapture?.(event.pointerId);
    // A window can lose focus without hiding the pane or releasing capture.
    window.addEventListener("blur", this.suspend);
    this.lastClientX = event.clientX;
    this.lastClientY = event.clientY;

    const existingAnchor = event.shiftKey ? this.selection?.anchor : undefined;
    this.mode =
      event.detail >= 3 ? "line" : event.detail === 2 ? "word" : "character";
    const anchor = existingAnchor ?? point;
    this.anchorRange = this.rangeForPoint(anchor, this.mode);
    const focusRange = this.rangeForPoint(point, this.mode);
    this.selection = selectionForRanges(
      anchor,
      point,
      this.anchorRange,
      focusRange,
      event.altKey,
    );
    this.meaningful = event.shiftKey || this.mode !== "character";
    this.commitSelection();
    this.options.onChange();
  };

  private readonly handleMouseDown = (event: MouseEvent): void => {
    if (event.button !== 0 || this.pointerId === null || !this.selection)
      return;
    event.preventDefault();
    event.stopPropagation();
    if (event.detail < 2) return;
    const point = this.pointFromClient(event.clientX, event.clientY, false);
    if (!point) return;

    this.mode = event.detail === 2 ? "word" : "line";
    const { anchor, rectangular } = this.selection;
    this.anchorRange = this.rangeForPoint(anchor, this.mode);
    this.selection = selectionForRanges(
      anchor,
      point,
      this.anchorRange,
      this.rangeForPoint(point, this.mode),
      rectangular,
    );
    this.meaningful = true;
    this.commitSelection();
    this.options.onChange();
  };

  private readonly handlePointerMove = (event: PointerEvent): void => {
    if (event.pointerType === "touch" && this.options.touchSelection) {
      if (this.touchPress) {
        if (event.pointerId !== this.touchPress.pointerId) return;
        const dx = event.clientX - this.touchPress.x;
        const dy = event.clientY - this.touchPress.y;
        if (dx * dx + dy * dy >= TOUCH_MOVE_THRESHOLD_PX ** 2)
          this.cancelTouchPress();
        return;
      }
      if (
        event.pointerId !== this.pointerId ||
        !this.selection ||
        !this.touchActive
      )
        return;
      event.preventDefault();
      this.lastClientX = event.clientX;
      this.lastClientY = event.clientY;
      this.updateFocus(event);
      if (this.touchActive) this.updateAutoScroll();
      return;
    }
    if (event.pointerId !== this.pointerId || !this.selection) return;
    // With chorded buttons, releasing the primary button can be a move
    // rather than a pointerup. Also recover if the release was missed.
    if ((event.buttons & 1) === 0) {
      this.suspend();
      return;
    }
    event.preventDefault();
    if (!this.passedMouseDragThreshold(event)) return;
    this.lastClientX = event.clientX;
    this.lastClientY = event.clientY;
    this.updateFocus(event);
    if (this.pointerId !== null) this.updateAutoScroll();
  };

  private readonly handlePointerUp = (event: PointerEvent): void => {
    if (event.pointerType === "touch" && this.options.touchSelection) {
      if (this.touchPress) {
        if (event.pointerId !== this.touchPress.pointerId) return;
        this.cancelTouchPress();
        // A tap without a long press clears the selection.
        this.clear();
        return;
      }
      if (event.pointerId !== this.pointerId || !this.touchActive) return;
      event.preventDefault();
      this.updateFocus(event);
      if (this.options.target.hasPointerCapture?.(event.pointerId)) {
        this.options.target.releasePointerCapture?.(event.pointerId);
      }
      this.pointerId = null;
      this.mousePress = null;
      this.touchActive = false;
      this.stopAutoScroll();
      return;
    }
    if (event.pointerId !== this.pointerId) return;
    event.preventDefault();
    if (this.passedMouseDragThreshold(event)) this.updateFocus(event);
    this.suspend();
  };

  private passedMouseDragThreshold(event: PointerEvent): boolean {
    if (this.meaningful || !this.mousePress) return true;
    const dx = event.clientX - this.mousePress.x;
    const dy = event.clientY - this.mousePress.y;
    if (dx * dx + dy * dy < MOUSE_DRAG_THRESHOLD_PX ** 2) return false;
    this.mousePress = null;
    return true;
  }

  private updateFocus(
    event: Pick<PointerEvent, "clientX" | "clientY" | "altKey">,
  ): void {
    this.reconcile();
    const point = this.pointFromClient(event.clientX, event.clientY, true);
    if (!point || !this.selection || !this.anchorRange) return;
    const focusRange = this.rangeForPoint(point, this.mode);
    const selection = selectionForRanges(
      this.selection.anchor,
      point,
      this.anchorRange,
      focusRange,
      this.selection.rectangular || event.altKey,
    );
    if (selectionsEqual(this.selection, selection)) return;
    if (event instanceof Event) selectionChangedByPointer.add(event);
    this.selection = selection;
    this.meaningful = true;
    this.commitSelection();
    this.options.onChange();
  }

  private rangeForPoint(
    point: TerminalBufferPoint,
    mode: SelectionMode,
  ): { readonly start: number; readonly end: number } {
    if (mode === "word") return this.options.model.wordRangeAt(point);
    if (mode === "line") {
      return {
        start: 0,
        end: this.options.model.lineEndColumn(point.line),
      };
    }
    return { start: point.column, end: point.column };
  }

  private pointFromEvent(event: PointerEvent): TerminalBufferPoint | null {
    return this.pointFromClient(event.clientX, event.clientY, false);
  }

  private pointFromClient(
    clientX: number,
    clientY: number,
    clamp: boolean,
  ): TerminalBufferPoint | null {
    const rect = this.options.target.getBoundingClientRect();
    const cell = this.options.cellSize();
    if (cell.width <= 0 || cell.height <= 0) return null;
    if (
      !clamp &&
      (clientX < rect.left ||
        clientX >= rect.right ||
        clientY < rect.top ||
        clientY >= rect.bottom)
    ) {
      return null;
    }
    const column = clampInteger(
      Math.floor((clientX - rect.left) / cell.width),
      0,
      this.options.model.cols - 1,
    );
    const row = clampInteger(
      Math.floor(
        (clientY - rect.top + (this.options.gridShiftY?.() ?? 0)) / cell.height,
      ),
      0,
      this.options.model.rows - 1,
    );
    return {
      line: this.options.model.bufferLineAtViewportRow(row),
      column,
    };
  }

  private atScrollBoundary(direction: number): boolean {
    const { offset, history } = this.options.model.scrollPosition();
    return direction < 0 ? offset >= history : offset <= 0;
  }

  private updateAutoScroll(): void {
    this.pausedDirection = 0;
    const rect = this.options.target.getBoundingClientRect();
    if (this.lastClientY >= rect.top && this.lastClientY <= rect.bottom) {
      this.stopAutoScroll();
      return;
    }
    if (this.autoScrollFrame !== null) return;
    let lastFrame: number | null = null;
    let pendingRows = 0;
    const tick = (now: number) => {
      this.autoScrollFrame = null;
      if (this.pointerId === null) return;
      const currentRect = this.options.target.getBoundingClientRect();
      // Layout can move the pane back under a stationary pointer between frames.
      if (
        this.lastClientY >= currentRect.top &&
        this.lastClientY <= currentRect.bottom
      ) {
        return;
      }
      const overflow =
        this.lastClientY < currentRect.top
          ? this.lastClientY - currentRect.top
          : this.lastClientY - currentRect.bottom;
      const cellHeight = Math.max(1, this.options.cellSize().height);
      const direction = Math.sign(overflow);
      // Native scroll requests are asynchronous. Finish the drag focus on
      // the last visible row once the viewport reports the requested edge.
      if (this.atScrollBoundary(direction)) {
        this.pausedDirection = direction;
        this.updateFocus({
          clientX: this.lastClientX,
          clientY: this.lastClientY,
          altKey: this.selection?.rectangular ?? false,
        });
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
        this.updateFocus({
          clientX: this.lastClientX,
          clientY: this.lastClientY,
          altKey: this.selection?.rectangular ?? false,
        });
        // Scrolling can prune the selection and end the drag.
        if (this.pointerId === null) return;
      }
      this.autoScrollFrame = requestAnimationFrame(tick);
    };
    this.autoScrollFrame = requestAnimationFrame(tick);
  }

  private stopAutoScroll(): void {
    this.pausedDirection = 0;
    if (this.autoScrollFrame !== null)
      cancelAnimationFrame(this.autoScrollFrame);
    this.autoScrollFrame = null;
  }

  private commitSelection(): void {
    // Native pins preserve the pending drag anchor across output and reflow.
    this.options.model.setSelection?.(this.selection);
  }
}

export function shouldStartTerminalSelection(
  event: Pick<
    PointerEvent,
    "button" | "defaultPrevented" | "shiftKey" | "target"
  >,
  shouldIgnoreTarget: (target: EventTarget | null) => boolean,
  mouseTracking: boolean,
  selectWhileMouseTracking = false,
): boolean {
  return (
    !event.defaultPrevented &&
    event.button === 0 &&
    !shouldIgnoreTarget(event.target) &&
    (!mouseTracking || event.shiftKey || selectWhileMouseTracking)
  );
}

export function selectionContains(
  selection: TerminalBufferSelection,
  point: TerminalBufferPoint,
): boolean {
  return selectionBoundsContain(
    normalizeSelectionBounds(selection),
    point.line,
    point.column,
  );
}

export function selectionBoundsContain(
  bounds: TerminalSelectionBounds,
  line: number,
  column: number,
): boolean {
  if (bounds.rectangular) {
    return (
      line >= bounds.startLine &&
      line <= bounds.endLine &&
      column >= bounds.left &&
      column <= bounds.right
    );
  }
  if (line < bounds.startLine || line > bounds.endLine) return false;
  if (bounds.startLine === bounds.endLine) {
    return column >= bounds.startColumn && column <= bounds.endColumn;
  }
  if (line === bounds.startLine) return column >= bounds.startColumn;
  if (line === bounds.endLine) return column <= bounds.endColumn;
  return true;
}

export function normalizeSelectionBounds(
  selection: TerminalBufferSelection,
): TerminalSelectionBounds {
  const anchorBeforeFocus =
    comparePoints(selection.anchor, selection.focus) <= 0;
  const start = anchorBeforeFocus ? selection.anchor : selection.focus;
  const end = anchorBeforeFocus ? selection.focus : selection.anchor;
  return {
    startLine: start.line,
    startColumn: start.column,
    endLine: end.line,
    endColumn: end.column,
    left: Math.min(selection.anchor.column, selection.focus.column),
    right: Math.max(selection.anchor.column, selection.focus.column),
    rectangular: selection.rectangular,
  };
}

export function normalizeSelection(selection: TerminalBufferSelection): {
  readonly start: TerminalBufferPoint;
  readonly end: TerminalBufferPoint;
  readonly left: number;
  readonly right: number;
} {
  const anchorBeforeFocus =
    comparePoints(selection.anchor, selection.focus) <= 0;
  return {
    start: anchorBeforeFocus ? selection.anchor : selection.focus,
    end: anchorBeforeFocus ? selection.focus : selection.anchor,
    left: Math.min(selection.anchor.column, selection.focus.column),
    right: Math.max(selection.anchor.column, selection.focus.column),
  };
}

function selectionForRanges(
  anchor: TerminalBufferPoint,
  focus: TerminalBufferPoint,
  anchorRange: { readonly start: number; readonly end: number },
  focusRange: { readonly start: number; readonly end: number },
  rectangular: boolean,
): TerminalBufferSelection {
  const forward = comparePoints(anchor, focus) <= 0;
  return {
    anchor: {
      line: anchor.line,
      column: forward ? anchorRange.start : anchorRange.end,
    },
    focus: {
      line: focus.line,
      column: forward ? focusRange.end : focusRange.start,
    },
    rectangular,
  };
}

function comparePoints(
  left: TerminalBufferPoint,
  right: TerminalBufferPoint,
): number {
  return left.line === right.line
    ? left.column - right.column
    : left.line - right.line;
}

function selectionsEqual(
  left: TerminalBufferSelection | null,
  right: TerminalBufferSelection | null,
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  return (
    left.rectangular === right.rectangular &&
    left.anchor.line === right.anchor.line &&
    left.anchor.column === right.anchor.column &&
    left.focus.line === right.focus.line &&
    left.focus.column === right.focus.column
  );
}

function clampInteger(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.min(max, Math.max(min, Math.trunc(value)));
}
