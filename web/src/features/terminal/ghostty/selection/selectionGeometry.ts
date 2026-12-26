import type {
  GhosttyTerminalModelApi,
  TerminalBufferPoint,
  TerminalBufferSelection,
} from "../ghosttyTerminalModel";

export type SelectionMode = "character" | "word" | "line";
export const MOUSE_DRAG_THRESHOLD_PX = 3;
export const TOUCH_MOVE_THRESHOLD_PX = 10;
export const TOUCH_LONG_PRESS_MS = 500;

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
   * The web terminal reserves plain drags for selection even while the
   * program tracks the mouse. The desktop keeps Shift+drag.
   */
  readonly selectWhileMouseTracking?: boolean;
  /**
   * Touch: a long press selects the word under the finger; a swipe, a pinch
   * and a tap keep their usual behavior.
   */
  readonly touchSelection?: boolean;
  readonly touchLongPressMs?: number;
  readonly onTouchTap?: (event: PointerEvent) => void;
  /** The selection claimed the pointer: focus the input and activate the pane. */
  readonly onSelectionPress?: () => void;
};

export type TouchPress = {
  readonly pointerId: number;
  readonly x: number;
  readonly y: number;
  readonly timer: ReturnType<typeof setTimeout>;
};

export function movedBeyondTap(press: TouchPress, event: PointerEvent): boolean {
  const dx = event.clientX - press.x;
  const dy = event.clientY - press.y;
  return dx * dx + dy * dy >= TOUCH_MOVE_THRESHOLD_PX ** 2;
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

export function selectionForRanges(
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

export function selectionsEqual(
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

export function clampInteger(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.min(max, Math.max(min, Math.trunc(value)));
}

export function selectionRangeForPoint(
  model: GhosttyTerminalModelApi,
  point: TerminalBufferPoint,
  mode: SelectionMode,
): { readonly start: number; readonly end: number } {
  if (mode === "word") return model.wordRangeAt(point);
  if (mode === "line") {
    return { start: 0, end: model.lineEndColumn(point.line) };
  }
  return { start: point.column, end: point.column };
}

/** The buffer cell under a pointer; null outside the pane unless `clamp` is set. */
export function selectionPointFromClient(
  options: Pick<
    TerminalSelectionControllerOptions,
    "model" | "target" | "cellSize" | "gridShiftY"
  >,
  clientX: number,
  clientY: number,
  clamp: boolean,
): TerminalBufferPoint | null {
  const rect = options.target.getBoundingClientRect();
  const cell = options.cellSize();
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
    options.model.cols - 1,
  );
  const row = clampInteger(
    Math.floor(
      (clientY - rect.top + (options.gridShiftY?.() ?? 0)) / cell.height,
    ),
    0,
    options.model.rows - 1,
  );
  return { line: options.model.bufferLineAtViewportRow(row), column };
}
