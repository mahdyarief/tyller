/**
 * Adapted from xterm.js's GlyphRenderer, RectangleRenderer, and WebglRenderer.
 * Copyright (c) 2018 The xterm.js authors. MIT licensed.
 */

import { CellFlags } from "@tyller/ghostty-core/protocol";
import { blockCursorSpan } from "../gpu/cursorText";
import { rgbToInt } from "../gpu/terminalVisuals";
import type { WebGlCellModel } from "./WebGlCellModel";
import {
  INITIAL_RECTANGLE_CAPACITY,
  nextPowerOfTwo,
  RECTANGLE_FLOATS,
  type RectangleVertices,
  type WebGlRendererFrame,
  type WebGlRendererProfile,
  writeNormalizedPackedColor,
} from "./webGlRendererModel";

/** The rectangles under the glyphs: backgrounds and text decorations, and the cursor. */
export class WebGlRectangles {
  readonly background: RectangleVertices = {
    attributes: new Float32Array(INITIAL_RECTANGLE_CAPACITY * RECTANGLE_FLOATS),
    count: 0,
  };
  readonly cursor: RectangleVertices = {
    attributes: new Float32Array(RECTANGLE_FLOATS * 4),
    count: 0,
  };
  /** Rows whose rectangles no longer match their cells. */
  dirtyRows = new Uint8Array(0);
  /** The cells a drawn block cursor covers (count 0: none); their glyphs take the cursor text colour. */
  blockColumn = 0;
  blockRow = 0;
  blockCount = 0;
  uploadedBytes = 0;
  gpuBytes = 0;
  /** Index of each row's first rectangle, and one past the last. */
  private rowStarts = new Uint32Array(0);
  private readonly scratch: RectangleVertices = {
    attributes: new Float32Array(0),
    count: 0,
  };
  private readonly uploadedCursor = new Float32Array(RECTANGLE_FLOATS);
  private uploadedCursorCount = -1;

  get byteSize(): number {
    return (
      this.background.attributes.byteLength +
      this.rowStarts.byteLength +
      this.dirtyRows.byteLength +
      this.scratch.attributes.byteLength +
      this.cursor.attributes.byteLength +
      this.uploadedCursor.byteLength
    );
  }

  setRows(rows: number): void {
    if (this.dirtyRows.length === rows) return;
    this.dirtyRows = new Uint8Array(rows);
    this.rowStarts = new Uint32Array(rows + 1);
  }

  /** The cursor is uploaded again with the next frame. */
  forgetCursor(): void {
    this.uploadedCursorCount = -1;
  }

  /** The GPU buffers are new and empty. */
  contextRestored(): void {
    this.gpuBytes = 0;
    this.forgetCursor();
  }

  dispose(): void {
    this.background.attributes = new Float32Array(0);
    this.rowStarts = new Uint32Array(0);
    this.dirtyRows = new Uint8Array(0);
    this.scratch.attributes = new Float32Array(0);
    this.gpuBytes = 0;
    this.cursor.attributes = new Float32Array(0);
  }

  /** Rebuilds the rows marked dirty, or all of them, and uploads what changed. */
  buildBackgrounds(
    full: boolean,
    cells: WebGlCellModel,
    profile: WebGlRendererProfile,
    gl: WebGL2RenderingContext,
    buffer: WebGLBuffer,
  ): void {
    const vertices = this.background;
    const { rows } = cells;
    let first = vertices.count;
    let last = 0;
    if (full) {
      let count = 0;
      for (let row = 0; row < rows; row++) {
        this.rowStarts[row] = count;
        count = buildBackgroundRow(cells, profile, row, vertices, count);
      }
      this.rowStarts[rows] = count;
      vertices.count = count;
      first = 0;
      last = count;
    } else {
      for (let row = 0; row < rows; row++) {
        if (!this.dirtyRows[row]) continue;
        const start = this.rowStarts[row];
        const end = this.rowStarts[row + 1];
        const count = buildBackgroundRow(cells, profile, row, this.scratch, 0);
        if (count !== end - start) {
          // Structural changes rebuild the compact stream; stable rows use range uploads.
          this.buildBackgrounds(true, cells, profile, gl, buffer);
          return;
        }
        vertices.attributes.set(
          this.scratch.attributes.subarray(0, count * RECTANGLE_FLOATS),
          start * RECTANGLE_FLOATS,
        );
        first = Math.min(first, start);
        last = Math.max(last, end);
      }
    }
    this.dirtyRows.fill(0);
    const required = vertices.count * RECTANGLE_FLOATS * 4;
    if (!required) return;
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    if (
      required > this.gpuBytes ||
      this.gpuBytes > Math.max(required * 4, 4096)
    ) {
      gl.bufferData(
        gl.ARRAY_BUFFER,
        vertices.attributes.subarray(0, vertices.count * RECTANGLE_FLOATS),
        gl.DYNAMIC_DRAW,
      );
      this.gpuBytes = required;
      this.uploadedBytes += required;
    } else if (last > first) {
      const data = vertices.attributes.subarray(
        first * RECTANGLE_FLOATS,
        last * RECTANGLE_FLOATS,
      );
      gl.bufferSubData(gl.ARRAY_BUFFER, first * RECTANGLE_FLOATS * 4, data);
      this.uploadedBytes += data.byteLength;
    }
  }

  /** Moves the cursor's rectangle; true when it changed and was uploaded. */
  updateCursor(
    frame: WebGlRendererFrame,
    cells: WebGlCellModel,
    profile: WebGlRendererProfile,
    gl: WebGL2RenderingContext,
    buffer: WebGLBuffer,
  ): boolean {
    const { cols, rows, widths } = cells;
    const vertices = this.cursor;
    vertices.count = 0;
    this.blockCount = 0;
    if (!frame.cursorVisible) {
      return this.uploadCursor(gl, buffer);
    }
    const cursor = frame.model.cursor();
    if (
      !cursor.visible ||
      cursor.x < 0 ||
      cursor.x >= cols ||
      cursor.y < 0 ||
      cursor.y >= rows
    ) {
      return this.uploadCursor(gl, buffer);
    }

    const color = rgbToInt(profile.theme.cursor);
    if (cursor.style === "bar") {
      writeRectangle(
        cols,
        rows,
        vertices,
        0,
        cursor.x,
        cursor.y,
        0.12,
        1,
        color,
        1,
      );
    } else if (cursor.style === "underline") {
      writeRectangle(
        cols,
        rows,
        vertices,
        0,
        cursor.x,
        cursor.y + 0.88,
        1,
        0.12,
        color,
        1,
      );
    } else {
      const at = cursor.y * cols + cursor.x;
      const span = blockCursorSpan(
        cursor.x,
        widths[at],
        cols,
        cursor.x > 0 ? widths[at - 1] : 1,
      );
      writeRectangle(
        cols,
        rows,
        vertices,
        0,
        span.start,
        cursor.y,
        span.count,
        1,
        color,
        1,
      );
      this.blockColumn = span.start;
      this.blockRow = cursor.y;
      this.blockCount = span.count;
    }
    vertices.count = 1;
    return this.uploadCursor(gl, buffer);
  }

  private uploadCursor(
    gl: WebGL2RenderingContext,
    buffer: WebGLBuffer,
  ): boolean {
    const vertices = this.cursor;
    const length = vertices.count * RECTANGLE_FLOATS;
    let changed = this.uploadedCursorCount !== vertices.count;
    for (let index = 0; index < length && !changed; index++)
      changed = this.uploadedCursor[index] !== vertices.attributes[index];
    if (!changed) return false;
    this.uploadedCursorCount = vertices.count;
    if (length) {
      this.uploadedCursor.set(vertices.attributes.subarray(0, length));
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      gl.bufferData(
        gl.ARRAY_BUFFER,
        vertices.attributes.subarray(0, length),
        gl.DYNAMIC_DRAW,
      );
    }
    return true;
  }
}

/** Writes one row's rectangles from index `count` on; returns the next free index. */
function buildBackgroundRow(
  cells: WebGlCellModel,
  profile: WebGlRendererProfile,
  row: number,
  vertices: RectangleVertices,
  count: number,
): number {
  const { cols, rows, backgrounds, decorations } = cells;
  const cellFlags = cells.flags;
  const defaultBackground = rgbToInt(profile.theme.background);
  let runStart = -1;
  let runColor = defaultBackground;
  for (let column = 0; column <= cols; column += 1) {
    const index = row * cols + column;
    const color = column < cols ? backgrounds[index] : defaultBackground;
    if (color === runColor) continue;
    if (runStart >= 0 && runColor !== defaultBackground) {
      writeRectangle(
        cols,
        rows,
        vertices,
        count++,
        runStart,
        row,
        column - runStart,
        1,
        runColor,
        1,
      );
    }
    runStart = column;
    runColor = color;
  }

  for (let column = 0; column < cols; column += 1) {
    const index = row * cols + column;
    const flags = cellFlags[index];
    const decoration = decorations[index];
    const underlineStyle = decoration & 7;
    if (underlineStyle !== 0) {
      const pixelLine = 1 / profile.metrics.deviceCellHeight;
      const patterned = underlineStyle >= 2;
      writeRectangle(
        cols,
        rows,
        vertices,
        count++,
        column,
        row + (patterned ? 0.78 : 0.88),
        1,
        Math.max(pixelLine, patterned ? 0.2 : 0.05),
        cells.underlineColors[index],
        1,
        underlineStyle,
      );
    }
    if ((flags & CellFlags.STRIKETHROUGH) !== 0) {
      writeRectangle(
        cols,
        rows,
        vertices,
        count++,
        column,
        row + 0.5,
        1,
        Math.max(1 / profile.metrics.deviceCellHeight, 0.05),
        cells.foregrounds[index],
        1,
      );
    }
    if ((decoration & 8) !== 0) {
      writeRectangle(
        cols,
        rows,
        vertices,
        count++,
        column,
        row + 0.08,
        1,
        Math.max(1 / profile.metrics.deviceCellHeight, 0.05),
        cells.foregrounds[index],
        1,
      );
    }
  }
  return count;
}

function writeRectangle(
  cols: number,
  rows: number,
  vertices: RectangleVertices,
  rectangle: number,
  x: number,
  y: number,
  width: number,
  height: number,
  color: number,
  alpha: number,
  decorationStyle = 0,
): void {
  const offset = rectangle * RECTANGLE_FLOATS;
  if (vertices.attributes.length < offset + RECTANGLE_FLOATS) {
    const capacity = nextPowerOfTwo(rectangle + 1);
    const expanded = new Float32Array(capacity * RECTANGLE_FLOATS);
    expanded.set(vertices.attributes);
    vertices.attributes = expanded;
  }
  vertices.attributes[offset] = x / cols;
  vertices.attributes[offset + 1] = y / rows;
  vertices.attributes[offset + 2] = width / cols;
  vertices.attributes[offset + 3] = height / rows;
  writeNormalizedPackedColor(vertices.attributes, offset + 4, color, alpha);
  vertices.attributes[offset + 8] = decorationStyle;
}
