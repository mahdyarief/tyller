/**
 * Adapted from xterm.js's GlyphRenderer, RectangleRenderer, and WebglRenderer.
 * Copyright (c) 2018 The xterm.js authors. MIT licensed.
 */

import { CellFlags } from "@tyller/ghostty-core/protocol";
import type { TerminalCellReader } from "../core/packedCells";
import { isNeighbourAware, roomyAt } from "../gpu/GlyphPlacement";
import { rgbToInt } from "../gpu/terminalVisuals";
import { selectionBoundsContain } from "../selection/selectionGeometry";
import type { WebGlGlyphAtlas, WebGlGlyphEntry } from "./WebGlGlyphAtlas";
import {
  blendPackedRgb,
  cellIsBlank,
  cellIsSymbol,
  GLYPH_FLOATS,
  GLYPH_POSITION_OFFSET,
  nextPowerOfTwo,
  nextWebGlCellCapacity,
  resetGlyphGrid,
  SEARCH_ACTIVE_MATCH_BACKGROUND,
  SEARCH_MATCH_BACKGROUND,
  type WebGlRendererFrame,
  type WebGlRendererProfile,
  writeNormalizedPackedColor,
} from "./webGlRendererModel";

/** The visible cells as the renderer needs them: glyph instances, colours and flags. */
export class WebGlCellModel {
  cols = 0;
  rows = 0;
  /** The grid in device pixels. */
  gridWidth = 1;
  gridHeight = 1;
  capacity = 0;
  blinkingRowCount = 0;
  glyphAttributes = new Float32Array(0);
  backgrounds = new Uint32Array(0);
  foregrounds = new Uint32Array(0);
  underlineColors = new Uint32Array(0);
  flags = new Uint8Array(0);
  widths = new Uint8Array(0);
  decorations = new Uint8Array(0);
  private blinkingRows = new Uint8Array(0);
  private rowCapacity = 0;

  get byteSize(): number {
    return (
      this.blinkingRows.byteLength +
      this.glyphAttributes.byteLength +
      this.backgrounds.byteLength +
      this.foregrounds.byteLength +
      this.underlineColors.byteLength +
      this.flags.byteLength +
      this.widths.byteLength +
      this.decorations.byteLength
    );
  }

  /** Makes room for the grid it was just given and lays it out. */
  layout(): void {
    const { cols, rows } = this;
    const cells = cols * rows;
    if (cells > this.capacity)
      this.allocate(nextWebGlCellCapacity(this.capacity, cells));
    if (rows > this.rowCapacity) {
      this.rowCapacity = nextPowerOfTwo(rows);
      this.blinkingRows = new Uint8Array(this.rowCapacity);
    } else {
      this.blinkingRows.fill(0, 0, rows);
    }
    this.blinkingRowCount = 0;

    resetGlyphGrid(this.glyphAttributes, cols, rows);
  }

  /** Shrinks arrays a larger grid left behind; true when it did, and the cells must be rebuilt. */
  compact(): boolean {
    const targetCells = nextWebGlCellCapacity(0, this.cols * this.rows);
    const compactCells =
      this.capacity >= targetCells * 2 && this.capacity - targetCells >= 4_096;
    const targetRows = nextPowerOfTwo(this.rows);
    const compactRows = this.rowCapacity >= targetRows * 2;
    if (!compactCells && !compactRows) return false;

    if (compactCells) this.allocate(targetCells);
    if (compactRows) {
      this.rowCapacity = targetRows;
      this.blinkingRows = new Uint8Array(this.rowCapacity);
    }
    this.blinkingRowCount = 0;
    resetGlyphGrid(this.glyphAttributes, this.cols, this.rows);
    return true;
  }

  reset(): void {
    resetGlyphGrid(this.glyphAttributes, this.cols, this.rows);
    const cells = this.cols * this.rows;
    this.backgrounds.fill(0, 0, cells);
    this.foregrounds.fill(0, 0, cells);
    this.underlineColors.fill(0, 0, cells);
    this.flags.fill(0, 0, cells);
    this.widths.fill(1, 0, cells);
    this.decorations.fill(0, 0, cells);
    this.blinkingRows.fill(0, 0, this.rows);
    this.blinkingRowCount = 0;
  }

  dispose(): void {
    this.allocate(0);
    this.blinkingRows = new Uint8Array(0);
  }

  /** Reads rows of the frame's cells; marks and reports the rows whose rectangles changed. */
  buildRows(
    frame: WebGlRendererFrame,
    cells: TerminalCellReader,
    profile: WebGlRendererProfile,
    atlas: WebGlGlyphAtlas,
    rectangleDirtyRows: Uint8Array,
    firstRow: number,
    lastRow: number,
  ): boolean {
    const { cols, rows, gridWidth, gridHeight } = this;
    const {
      glyphAttributes,
      backgrounds,
      foregrounds,
      underlineColors,
      widths,
      decorations,
    } = this;
    const cellFlags = this.flags;
    const { selection } = frame;
    const { theme } = profile;
    const themeBackground = rgbToInt(theme.background);
    const selectionColor = rgbToInt(theme.selection.color);
    const leftPadding = Math.max(
      0,
      Math.floor((profile.metrics.font.letterSpacing * profile.scale) / 2),
    );
    let rectanglesChanged = false;
    const first = Math.max(0, firstRow);
    const last = Math.min(rows - 1, lastRow);
    const viewportOrigin = frame.model.viewportOriginLine();

    for (let row = first; row <= last; row += 1) {
      let rowHasBlinkingCell = false;
      let rowRectanglesChanged = false;
      let previousBackground = themeBackground;
      for (let column = 0; column < cols; column += 1) {
        const cellIndex = row * cols + column;
        const glyphIndex = cellIndex * GLYPH_FLOATS;
        const width = cells.width(cellIndex);
        widths[cellIndex] = width;
        glyphAttributes.fill(0, glyphIndex, glyphIndex + GLYPH_POSITION_OFFSET);
        if (width === 0) {
          rowRectanglesChanged ||=
            backgrounds[cellIndex] !== previousBackground ||
            decorations[cellIndex] !== 0 ||
            (cellFlags[cellIndex] & CellFlags.STRIKETHROUGH) !== 0;
          backgrounds[cellIndex] = previousBackground;
          foregrounds[cellIndex] = 0;
          underlineColors[cellIndex] = 0;
          cellFlags[cellIndex] = 0;
          decorations[cellIndex] = 0;
          continue;
        }

        const flags = cells.flags(cellIndex);
        rowHasBlinkingCell ||= (flags & CellFlags.BLINK) !== 0;
        let foreground = cells.foregroundPacked(cellIndex);
        let background = cells.backgroundPacked(cellIndex);
        if ((flags & CellFlags.INVERSE) !== 0) {
          const originalForeground = foreground;
          foreground = background;
          background = originalForeground;
        }
        const searchMatch = frame.searchMatchAt(row, column);
        if (searchMatch !== 0) {
          background =
            searchMatch === 2
              ? SEARCH_ACTIVE_MATCH_BACKGROUND
              : SEARCH_MATCH_BACKGROUND;
        }
        if (
          selection &&
          selectionBoundsContain(selection, viewportOrigin + row, column)
        ) {
          background = blendPackedRgb(
            background,
            selectionColor,
            theme.selection.alpha,
          );
        }
        const underlineColor = cells.underlineColorPacked(cellIndex);
        const decoration =
          cells.underlineStyle(cellIndex) | (cells.overline(cellIndex) ? 8 : 0);
        rowRectanglesChanged ||=
          backgrounds[cellIndex] !== background ||
          decorations[cellIndex] !== decoration ||
          ((cellFlags[cellIndex] ^ flags) & CellFlags.STRIKETHROUGH) !== 0 ||
          ((decoration !== 0 || (flags & CellFlags.STRIKETHROUGH) !== 0) &&
            foregrounds[cellIndex] !== foreground) ||
          ((decoration & 7) !== 0 &&
            underlineColors[cellIndex] !== underlineColor);
        backgrounds[cellIndex] = background;
        foregrounds[cellIndex] = foreground;
        underlineColors[cellIndex] = underlineColor;
        cellFlags[cellIndex] = flags;
        decorations[cellIndex] = decoration;

        const codepoint = cells.codepoint(cellIndex);
        if (
          codepoint !== 0 &&
          codepoint !== 32 &&
          (flags & CellFlags.INVISIBLE) === 0
        ) {
          const grapheme =
            cells.graphemeLength(cellIndex) > 0
              ? frame.model.grapheme(row, column)
              : null;
          const glyph = atlas.glyph(
            codepoint,
            grapheme,
            flags,
            grapheme !== null ||
              !isNeighbourAware(codepoint) ||
              roomyAt(
                column,
                cols,
                column + 1 < cols && cellIsBlank(cells, cellIndex + 1),
                column > 0 && cellIsSymbol(cells, cellIndex - 1),
              ),
          );
          writeGlyph(
            glyphAttributes,
            glyphIndex,
            glyph,
            foreground,
            ((flags & CellFlags.FAINT) !== 0 ? 0.5 : 1) *
              ((flags & CellFlags.BLINK) !== 0 ? -1 : 1),
            previousBackground !== background,
            leftPadding,
            gridWidth,
            gridHeight,
          );
        }
        previousBackground = background;
      }
      if (rowRectanglesChanged) rectangleDirtyRows[row] = 1;
      rectanglesChanged ||= rowRectanglesChanged;
      const hadBlinkingCell = this.blinkingRows[row] !== 0;
      if (hadBlinkingCell !== rowHasBlinkingCell) {
        this.blinkingRowCount += rowHasBlinkingCell ? 1 : -1;
        this.blinkingRows[row] = rowHasBlinkingCell ? 1 : 0;
      }
    }
    return rectanglesChanged;
  }

  private allocate(capacity: number): void {
    this.capacity = capacity;
    this.glyphAttributes = new Float32Array(capacity * GLYPH_FLOATS);
    this.backgrounds = new Uint32Array(capacity);
    this.foregrounds = new Uint32Array(capacity);
    this.underlineColors = new Uint32Array(capacity);
    this.flags = new Uint8Array(capacity);
    this.widths = new Uint8Array(capacity);
    this.decorations = new Uint8Array(capacity);
  }
}

/** Writes a glyph's instance, cut at the cell's left edge when a new background starts there. */
function writeGlyph(
  attributes: Float32Array,
  index: number,
  glyph: WebGlGlyphEntry,
  foreground: number,
  alpha: number,
  clipLeft: boolean,
  leftPadding: number,
  gridWidth: number,
  gridHeight: number,
): void {
  let offsetX = glyph.originOffsetX;
  let width = glyph.width;
  let uvMinX = glyph.uvMinX;
  const uvMaxX = glyph.uvMaxX;
  if (clipLeft && offsetX < -leftPadding) {
    const clipped = Math.min(width, -leftPadding - offsetX);
    offsetX += clipped;
    width -= clipped;
    const uvWidth = glyph.uvMaxX - glyph.uvMinX;
    uvMinX += uvWidth * (clipped / glyph.width);
  }

  attributes[index] = offsetX;
  attributes[index + 1] = glyph.originOffsetY;
  attributes[index + 2] = width / gridWidth;
  attributes[index + 3] = glyph.height / gridHeight;
  attributes[index + 4] = uvMinX;
  attributes[index + 5] = glyph.uvMinY;
  attributes[index + 6] = uvMaxX - uvMinX;
  attributes[index + 7] = glyph.uvMaxY - glyph.uvMinY;
  writeNormalizedPackedColor(attributes, index + 8, foreground, alpha);
  attributes[index + 12] = glyph.intrinsicColor ? 1 : glyph.exact ? 2 : 0;
}
