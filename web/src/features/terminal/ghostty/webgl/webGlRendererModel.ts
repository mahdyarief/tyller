/**
 * Adapted from xterm.js's GlyphRenderer, RectangleRenderer, and WebglRenderer.
 * Copyright (c) 2018 The xterm.js authors. MIT licensed.
 */

import type { TerminalDamage } from "@/features/terminal/backend/contracts";
import { CellFlags, NO_IMAGES } from "@tyller/ghostty-core/protocol";
import type { TerminalCellReader } from "../core/packedCells";
import type { GhosttyTerminalModelApi } from "../ghosttyTerminalModel";
import { isNonGraphicsSymbol } from "../gpu/GlyphPlacement";
import type {
  TerminalFontMetrics,
  TerminalGpuTheme,
} from "../gpu/terminalVisuals";
import type { TextContrast } from "../gpu/textContrast";
import {
  selectionBoundsContain,
  type TerminalSelectionBounds,
} from "../selection/TerminalSelectionController";
import { paintImages } from "./canvasImages";

export const GLYPH_FLOATS = 15;
export const GLYPH_POSITION_OFFSET = 13;
export const RECTANGLE_FLOATS = 9;
export const INITIAL_RECTANGLE_CAPACITY = 64;
export const MAX_SURFACE_CELLS = 262_144;
const CELL_CAPACITY_ALIGNMENT = 256;
const MIN_CELL_CAPACITY = 1_024;
export const CONTEXT_RESTORE_TIMEOUT_MS = 3_000;
export const SEARCH_MATCH_BACKGROUND = 0x515c6a;
export const SEARCH_ACTIVE_MATCH_BACKGROUND = 0xd18616;

export type WebGlRendererProfile = {
  readonly metrics: TerminalFontMetrics;
  readonly theme: TerminalGpuTheme;
  readonly scale: number;
  readonly contrast: TextContrast;
};

export type WebGlRendererFrame = {
  readonly model: GhosttyTerminalModelApi;
  readonly damage: TerminalDamage;
  readonly cursorVisible: boolean;
  readonly textBlinkVisible: boolean;
  readonly selection: TerminalSelectionBounds | null;
  readonly searchMatchAt: (row: number, column: number) => 0 | 1 | 2;
};

export type WebGlCellRendererStats = {
  readonly cells: number;
  readonly cellCapacity: number;
  readonly backingStoreResizes: number;
  readonly glyphs: number;
  readonly atlasBytes: number;
  readonly atlasUploads: number;
  readonly atlasUploadedBytes: number;
  readonly cpuBufferBytes: number;
  readonly gpuBufferBytes: number;
  readonly canvasColorBytes: number;
  readonly frames: number;
  readonly uploads: number;
  readonly uploadedGlyphBytes: number;
  readonly uploadedRectangleBytes: number;
  readonly contextRecoveries: number;
};

export type RectangleVertices = {
  attributes: Float32Array;
  count: number;
};

/** No glyph is drawn in the cell: empty, a space or invisible text (the WebGPU glyph id 0). */
export function cellIsBlank(cells: TerminalCellReader, index: number): boolean {
  const codepoint = cells.codepoint(index);
  return (
    codepoint === 0 ||
    codepoint === 32 ||
    (cells.flags(index) & CellFlags.INVISIBLE) !== 0
  );
}

export function cellIsSymbol(
  cells: TerminalCellReader,
  index: number,
): boolean {
  return (
    cells.graphemeLength(index) === 0 &&
    (cells.flags(index) & CellFlags.INVISIBLE) === 0 &&
    isNonGraphicsSymbol(cells.codepoint(index))
  );
}

export function rendererProfileKey(profile: WebGlRendererProfile): string {
  const font = profile.metrics.font;
  return [
    font.family,
    font.size,
    font.weight,
    font.lineHeight,
    font.letterSpacing,
    font.symbols ?? 0,
    profile.metrics.deviceCellWidth,
    profile.metrics.deviceCellHeight,
    profile.metrics.deviceBaseline,
    profile.scale,
  ].join("|");
}

export function resetGlyphGrid(
  attributes: Float32Array,
  cols: number,
  rows: number,
): void {
  const expectedLength = cols * rows * GLYPH_FLOATS;
  if (attributes.length < expectedLength) {
    throw new RangeError(
      `Glyph grid is too small: expected at least ${expectedLength}, received ${attributes.length}`,
    );
  }
  attributes.fill(0, 0, expectedLength);
  let index = 0;
  for (let row = 0; row < rows; row += 1) {
    for (let column = 0; column < cols; column += 1) {
      attributes[index + GLYPH_POSITION_OFFSET] = column / cols;
      attributes[index + GLYPH_POSITION_OFFSET + 1] = row / rows;
      index += GLYPH_FLOATS;
    }
  }
}

export function writeNormalizedPackedColor(
  target: Float32Array,
  offset: number,
  color: number,
  alpha: number,
): void {
  target[offset] = ((color >> 16) & 0xff) / 255;
  target[offset + 1] = ((color >> 8) & 0xff) / 255;
  target[offset + 2] = (color & 0xff) / 255;
  target[offset + 3] = alpha;
}

export function blendPackedRgb(
  background: number,
  foreground: number,
  alpha: number,
): number {
  const amount = Math.max(0, Math.min(1, alpha));
  const inverse = 1 - amount;
  const red = Math.round(
    ((background >> 16) & 0xff) * inverse +
      ((foreground >> 16) & 0xff) * amount,
  );
  const green = Math.round(
    ((background >> 8) & 0xff) * inverse + ((foreground >> 8) & 0xff) * amount,
  );
  const blue = Math.round(
    (background & 0xff) * inverse + (foreground & 0xff) * amount,
  );
  return (red << 16) | (green << 8) | blue;
}

export function nextPowerOfTwo(value: number): number {
  let result = 1;
  while (result < value) result *= 2;
  return result;
}

export function nextWebGlCellCapacity(
  current: number,
  required: number,
): number {
  if (!Number.isInteger(required) || required < 0) {
    throw new RangeError("WebGL cell capacity must be a non-negative integer");
  }
  if (required > MAX_SURFACE_CELLS) {
    throw new RangeError(
      `Terminal surface exceeds ${MAX_SURFACE_CELLS} visible cells`,
    );
  }
  if (required <= current) return current;
  const target =
    current > 0
      ? Math.max(required, Math.ceil(current * 1.5))
      : Math.max(MIN_CELL_CAPACITY, Math.ceil(required * 1.125));
  return Math.min(
    MAX_SURFACE_CELLS,
    Math.ceil(target / CELL_CAPACITY_ALIGNMENT) * CELL_CAPACITY_ALIGNMENT,
  );
}

export function paintCanvasFrame(
  ctx: CanvasRenderingContext2D,
  frame: WebGlRendererFrame,
  profile: WebGlRendererProfile,
): void {
  const { model } = frame;
  const { metrics, scale, theme } = profile;
  const {
    deviceCellWidth: w,
    deviceCellHeight: h,
    deviceBaseline,
    font,
  } = metrics;
  const cells = model.renderCells();
  const origin = model.viewportOriginLine();
  const images = model.inlineImages?.() ?? NO_IMAGES;
  ctx.font = `${font.weight} ${font.size * scale}px ${font.family}`;
  for (let row = 0; row < model.rows; row++) {
    for (let col = 0; col < model.cols; col++) {
      const i = row * model.cols + col;
      const span = cells.width(i);
      if (!span) continue;
      const flags = cells.flags(i);
      const inverse = flags & CellFlags.INVERSE;
      const bg = inverse ? cells.foreground(i) : cells.background(i);
      ctx.fillStyle = `rgb(${bg.join(" ")})`;
      ctx.fillRect(col * w, row * h, span * w, h);
      if (
        frame.selection &&
        selectionBoundsContain(frame.selection, origin + row, col)
      ) {
        ctx.fillStyle = `rgb(${theme.selection.color.join(" ")} / ${theme.selection.alpha})`;
        ctx.fillRect(col * w, row * h, span * w, h);
      }
      const match = frame.searchMatchAt(row, col);
      if (match) {
        ctx.fillStyle = match === 2 ? "#ff990099" : "#ffdd0066";
        ctx.fillRect(col * w, row * h, span * w, h);
      }
    }
  }
  paintImages(ctx, images, w, h, false);
  for (let row = 0; row < model.rows; row++) {
    for (let col = 0; col < model.cols; col++) {
      const i = row * model.cols + col;
      const span = cells.width(i);
      if (!span) continue;
      const flags = cells.flags(i);
      const inverse = flags & CellFlags.INVERSE;
      const cp = cells.codepoint(i);
      if (!cp || cp === 32 || flags & CellFlags.INVISIBLE) continue;
      const fg = inverse ? cells.background(i) : cells.foreground(i);
      ctx.fillStyle = `rgb(${fg.join(" ")})`;
      const text = cells.graphemeLength(i)
        ? model.grapheme(row, col)
        : String.fromCodePoint(cp);
      ctx.fillText(text, col * w, row * h + deviceBaseline, span * w);
    }
  }
  paintImages(ctx, images, w, h, true);
  const cursor = model.cursor();
  if (
    frame.cursorVisible &&
    cursor.visible &&
    model.scrollPosition().offset === 0
  ) {
    ctx.strokeStyle = `rgb(${theme.cursor.join(" ")})`;
    ctx.strokeRect(cursor.x * w + 0.5, cursor.y * h + 0.5, w - 1, h - 1);
  }
}
