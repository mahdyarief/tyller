import type { AdaptedGhosttyTerminalModel } from "@/features/terminal/ghostty/AdaptedGhosttyTerminalModel";

/**
 * How the monitor draws a host terminal on a small screen: pure decisions,
 * kept out of the component so they can be tested.
 */

/**
 * The smallest automatic scale: 11 CSS px text from the monitor's 13 px font.
 * A grid wider than that scrolls sideways instead of shrinking further.
 */
export const READING_SCALE_FLOOR = 11 / 13;
export const MIN_ZOOM = 0.25;
export const MAX_ZOOM = 4;
export const ZOOM_KEY = "tyller.monitor.zoom";

export function clampZoom(zoom: number): number {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));
}

/** The grid fits the width down to the floor; the user's zoom applies on top. */
export function readingScale(
  viewportWidth: number,
  naturalWidth: number,
  zoom: number,
): number {
  if (!viewportWidth || !naturalWidth) return zoom;
  return (
    Math.max(READING_SCALE_FLOOR, Math.min(1, viewportWidth / naturalWidth)) *
    zoom
  );
}

/**
 * A fitted view draws the shell at its own size; a grid another view sized
 * larger (a desktop pane) shrinks to stay whole instead of being cut off.
 */
export function fittedScale(
  box: { width: number; height: number },
  natural: { width: number; height: number },
): number {
  if (!box.width || !box.height || !natural.width || !natural.height) return 1;
  return Math.min(1, box.width / natural.width, box.height / natural.height);
}

/**
 * The grid's size in CSS pixels. The canvas itself may be larger: the
 * renderer rounds its backing store up so nearby sizes reuse it.
 */
export function gridCssSize(
  cols: number,
  rows: number,
  metrics: { deviceCellWidth: number; deviceCellHeight: number; scale: number },
): { width: number; height: number } {
  const scale = metrics.scale > 0 ? metrics.scale : 1;
  return {
    width: (cols * metrics.deviceCellWidth) / scale,
    height: (rows * metrics.deviceCellHeight) / scale,
  };
}

/** A zoom saved on this device, or 1 when there is none or it is not a number. */
export function parseStoredZoom(raw: string | null): number {
  const zoom = raw === null ? Number.NaN : Number(raw);
  return Number.isFinite(zoom) && zoom > 0 ? clampZoom(zoom) : 1;
}

/** The cursor cell, in the scrolled viewport's CSS pixels. */
export type CursorSpan = { left: number; right: number };

/** The cursor column is (at least partly) on screen horizontally. */
export function cursorInView(
  cursor: CursorSpan,
  view: { scrollLeft: number; clientWidth: number },
): boolean {
  return (
    cursor.right > view.scrollLeft &&
    cursor.left < view.scrollLeft + view.clientWidth
  );
}

/**
 * Where to scroll so the cursor is on screen, or null to stay put: when it
 * already is, when nothing scrolls sideways, or when the user scrolled away
 * from it (`following` false), like the jump-to-bottom rule.
 */
export function followCursorScrollLeft(
  cursor: CursorSpan,
  view: { scrollLeft: number; clientWidth: number; scrollWidth: number },
  following: boolean,
): number | null {
  if (!following || view.scrollWidth <= view.clientWidth) return null;
  if (cursorInView(cursor, view)) return null;
  const centred = cursor.left - view.clientWidth / 2;
  return Math.round(
    Math.max(0, Math.min(view.scrollWidth - view.clientWidth, centred)),
  );
}

export type GridSize = { cols: number; rows: number };

/**
 * The size to send to the host for "Fit to this screen", or null to send
 * nothing: when there is no fit, when it was the last size sent, or when the
 * shell already has it (a reload, or the replay echoing our own resize).
 * Only viewport changes call this, never the replay's resize events, so the
 * monitor never answers another view's resize with one of its own.
 */
export function resizeToSend(
  fit: GridSize | null,
  lastSent: GridSize | null,
  current: GridSize | null,
): GridSize | null {
  if (!fit) return null;
  if (sameSize(fit, lastSent) || sameSize(fit, current)) return null;
  return { cols: fit.cols, rows: fit.rows };
}

function sameSize(a: GridSize | null, b: GridSize | null): boolean {
  return a !== null && b !== null && a.cols === b.cols && a.rows === b.rows;
}

/** Whether the zoomed drawing itself can still move `dy` pixels vertically. */
export function viewportCanScroll(
  dy: number,
  el: { scrollTop: number; clientHeight: number; scrollHeight: number },
): boolean {
  if (dy > 0) return el.scrollTop + el.clientHeight < el.scrollHeight - 1;
  if (dy < 0) return el.scrollTop > 0;
  return false;
}

/** Whether the zoomed drawing is scrolled up from its newest lines. */
export function isAwayFromBottom(el: {
  scrollTop: number;
  clientHeight: number;
  scrollHeight: number;
}): boolean {
  return el.scrollHeight - el.scrollTop - el.clientHeight > 8;
}

export function cursorSpan(
  model: AdaptedGhosttyTerminalModel,
  cellWidth: number,
  scale: number,
): CursorSpan {
  const left = model.cursor().x * cellWidth * scale;
  return { left, right: left + cellWidth * scale };
}
