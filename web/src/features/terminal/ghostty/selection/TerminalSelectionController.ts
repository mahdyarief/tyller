import type {
  TerminalBufferPoint,
  TerminalBufferSelection,
} from "../ghosttyTerminalModel";
import { SelectionAutoScroll } from "./SelectionAutoScroll";
import {
  MOUSE_DRAG_THRESHOLD_PX,
  type SelectionMode,
  TOUCH_LONG_PRESS_MS,
  TOUCH_MOVE_THRESHOLD_PX,
  type TerminalSelectionBounds,
  type TerminalSelectionControllerOptions,
  type TouchPress,
  normalizeSelectionBounds,
  selectionBoundsContain,
  selectionChangedByPointer,
  selectionForRanges,
  selectionPointFromClient,
  selectionRangeForPoint,
  selectionsEqual,
  shouldStartTerminalSelection,
} from "./selectionGeometry";

export {
  selectionChangedByPointer,
  type TerminalSelectionBounds,
  type TerminalSelectionControllerOptions,
  shouldStartTerminalSelection,
  selectionContains,
  selectionBoundsContain,
  normalizeSelectionBounds,
  normalizeSelection,
} from "./selectionGeometry";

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
  private readonly autoScroll: SelectionAutoScroll;
  private touchPress: TouchPress | null = null;
  private touchActive = false;
  private suppressTouchMenu = false;
  private disposed = false;

  constructor(private readonly options: TerminalSelectionControllerOptions) {
    this.autoScroll = new SelectionAutoScroll(options, {
      active: () => this.pointerId !== null,
      clientY: () => this.lastClientY,
      updateFocus: () => this.updateFocusAtLastPointer(),
    });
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
    if (tracked !== null && this.autoScroll.canResume())
      this.autoScroll.update();
    if (tracked === undefined || selectionsEqual(this.selection, tracked)) {
      return false;
    }
    this.selection = tracked;
    this.meaningful =
      tracked !== null && (this.meaningful || this.pointerId === null);
    if (tracked && this.pointerId !== null) {
      this.anchorRange = selectionRangeForPoint(
        this.options.model,
        tracked.anchor,
        this.mode,
      );
    }
    if (!tracked) {
      this.anchorRange = null;
      if (this.pointerId === null) this.autoScroll.stop();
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
    this.autoScroll.stop();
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
    this.autoScroll.stop();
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
    const anchorRange = selectionRangeForPoint(
      this.options.model,
      point,
      "word",
    );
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

    const point = this.pointFromClient(event.clientX, event.clientY, false);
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
    this.anchorRange = selectionRangeForPoint(
      this.options.model,
      anchor,
      this.mode,
    );
    const focusRange = selectionRangeForPoint(
      this.options.model,
      point,
      this.mode,
    );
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
    this.anchorRange = selectionRangeForPoint(
      this.options.model,
      anchor,
      this.mode,
    );
    this.selection = selectionForRanges(
      anchor,
      point,
      this.anchorRange,
      selectionRangeForPoint(this.options.model, point, this.mode),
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
      if (this.touchActive) this.autoScroll.update();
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
    if (this.pointerId !== null) this.autoScroll.update();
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
      this.autoScroll.stop();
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
    const focusRange = selectionRangeForPoint(
      this.options.model,
      point,
      this.mode,
    );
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

  private pointFromClient(
    clientX: number,
    clientY: number,
    clamp: boolean,
  ): TerminalBufferPoint | null {
    return selectionPointFromClient(this.options, clientX, clientY, clamp);
  }

  /** Scrolling under a still pointer moves the focus to the cell now below it. */
  private updateFocusAtLastPointer(): void {
    this.updateFocus({
      clientX: this.lastClientX,
      clientY: this.lastClientY,
      altKey: this.selection?.rectangular ?? false,
    });
  }

  private commitSelection(): void {
    // Native pins preserve the pending drag anchor across output and reflow.
    this.options.model.setSelection?.(this.selection);
  }
}
