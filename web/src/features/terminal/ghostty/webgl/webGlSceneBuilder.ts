import { CellFlags } from "@tyller/ghostty-core/protocol";
import type { TerminalCellReader } from "../core/packedCells";
import { blockCursorSpan } from "../gpu/cursorText";
import { isNeighbourAware, roomyAt } from "../gpu/GlyphPlacement";
import { selectionBoundsContain } from "../selection/TerminalSelectionController";
import type { WebGlGlyphAtlas, WebGlGlyphEntry } from "./WebGlGlyphAtlas";
import {
  GLYPH_FLOATS, GLYPH_POSITION_OFFSET, INITIAL_RECTANGLE_CAPACITY, RECTANGLE_FLOATS,
  SEARCH_ACTIVE_MATCH_BACKGROUND, SEARCH_MATCH_BACKGROUND,
  type RectangleVertices, type WebGlRendererFrame, type WebGlRendererProfile,
  blendPackedRgb, cellIsBlank, cellIsSymbol, nextPowerOfTwo, packRgb,
  resetGlyphGrid, writeNormalizedPackedColor,
} from "./webGlRendererModel";

export interface WebGlSceneState {
  glyphAttributes: Float32Array;
  backgrounds: Uint32Array;
  foregrounds: Uint32Array;
  underlineColors: Uint32Array;
  flags: Uint8Array;
  widths: Uint8Array;
  decorations: Uint8Array;
  blinkingRows: Uint8Array;
  blinkingRowCount: number;
  blockColumn: number;
  blockRow: number;
  blockCount: number;
  readonly backgroundVertices: RectangleVertices;
  rectangleRows: Uint32Array;
  rectangleDirtyRows: Uint8Array;
  readonly rectangleScratch: RectangleVertices;
  uploadedRectangleBytes: number;
  backgroundGpuBytes: number;
  readonly cursorVertices: RectangleVertices;
  readonly uploadedCursor: Float32Array;
  uploadedCursorCount: number;
  cols: number;
  rows: number;
  gridWidth: number;
  gridHeight: number;
}

export function createWebGlSceneState(): WebGlSceneState {
  return {
    glyphAttributes: new Float32Array(0),
    backgrounds: new Uint32Array(0),
    foregrounds: new Uint32Array(0),
    underlineColors: new Uint32Array(0),
    flags: new Uint8Array(0),
    widths: new Uint8Array(0),
    decorations: new Uint8Array(0),
    blinkingRows: new Uint8Array(0),
    blinkingRowCount: 0,
    blockColumn: 0,
    blockRow: 0,
    blockCount: 0,
    backgroundVertices: { attributes: new Float32Array(INITIAL_RECTANGLE_CAPACITY * RECTANGLE_FLOATS), count: 0 },
    rectangleRows: new Uint32Array(0),
    rectangleDirtyRows: new Uint8Array(0),
    rectangleScratch: { attributes: new Float32Array(0), count: 0 },
    uploadedRectangleBytes: 0,
    backgroundGpuBytes: 0,
    cursorVertices: { attributes: new Float32Array(RECTANGLE_FLOATS * 4), count: 0 },
    uploadedCursor: new Float32Array(RECTANGLE_FLOATS),
    uploadedCursorCount: -1,
    cols: 0, rows: 0, gridWidth: 1, gridHeight: 1,
  };
}

export function allocateWebGlSceneCells(scene: WebGlSceneState, cellCapacity: number): void {
  scene.glyphAttributes = new Float32Array(cellCapacity * GLYPH_FLOATS);
  scene.backgrounds = new Uint32Array(cellCapacity);
  scene.foregrounds = new Uint32Array(cellCapacity);
  scene.underlineColors = new Uint32Array(cellCapacity);
  scene.flags = new Uint8Array(cellCapacity);
  scene.widths = new Uint8Array(cellCapacity);
  scene.decorations = new Uint8Array(cellCapacity);
}

export function resetWebGlSceneModel(scene: WebGlSceneState): void {
  scene.uploadedCursorCount = -1;
  resetGlyphGrid(scene.glyphAttributes, scene.cols, scene.rows);
  const cells = scene.cols * scene.rows;
  scene.backgrounds.fill(0, 0, cells);
  scene.foregrounds.fill(0, 0, cells);
  scene.underlineColors.fill(0, 0, cells);
  scene.flags.fill(0, 0, cells);
  scene.widths.fill(1, 0, cells);
  scene.decorations.fill(0, 0, cells);
  scene.blinkingRows.fill(0, 0, scene.rows);
  scene.blinkingRowCount = 0;
}

export function releaseWebGlSceneArrays(scene: WebGlSceneState): void {
  scene.glyphAttributes = new Float32Array(0);
  scene.backgrounds = new Uint32Array(0);
  scene.foregrounds = new Uint32Array(0);
  scene.underlineColors = new Uint32Array(0);
  scene.flags = new Uint8Array(0);
  scene.widths = new Uint8Array(0);
  scene.decorations = new Uint8Array(0);
  scene.blinkingRows = new Uint8Array(0);
  scene.backgroundVertices.attributes = new Float32Array(0);
  scene.rectangleRows = new Uint32Array(0);
  scene.rectangleDirtyRows = new Uint8Array(0);
  scene.rectangleScratch.attributes = new Float32Array(0);
  scene.backgroundGpuBytes = 0;
  scene.cursorVertices.attributes = new Float32Array(0);
}

export function buildWebGlRows(
  scene: WebGlSceneState,
  profile: WebGlRendererProfile,
  atlas: WebGlGlyphAtlas,
  frame: WebGlRendererFrame,
  cells: TerminalCellReader,
  firstRow: number,
  lastRow: number,
): boolean {
  let rectanglesChanged = false;
  const first = Math.max(0, firstRow);
  const last = Math.min(scene.rows - 1, lastRow);
  const viewportOrigin = frame.model.viewportOriginLine();

  for (let row = first; row <= last; row += 1) {
    let rowHasBlinkingCell = false;
    let rowRectanglesChanged = false;
    let previousBackground = packRgb(profile.theme.background);
    for (let column = 0; column < scene.cols; column += 1) {
      const cellIndex = row * scene.cols + column;
      const glyphIndex = cellIndex * GLYPH_FLOATS;
      const width = cells.width(cellIndex);
      scene.widths[cellIndex] = width;
      scene.glyphAttributes.fill(0, glyphIndex, glyphIndex + GLYPH_POSITION_OFFSET);
      if (width === 0) {
        rowRectanglesChanged ||=
          scene.backgrounds[cellIndex] !== previousBackground ||
          scene.decorations[cellIndex] !== 0 ||
          (scene.flags[cellIndex] & CellFlags.STRIKETHROUGH) !== 0;
        scene.backgrounds[cellIndex] = previousBackground;
        scene.foregrounds[cellIndex] = 0;
        scene.underlineColors[cellIndex] = 0;
        scene.flags[cellIndex] = 0;
        scene.decorations[cellIndex] = 0;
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
        background = searchMatch === 2 ? SEARCH_ACTIVE_MATCH_BACKGROUND : SEARCH_MATCH_BACKGROUND;
      }
      if (frame.selection && selectionBoundsContain(frame.selection, viewportOrigin + row, column)) {
        background = blendPackedRgb(background, packRgb(profile.theme.selection.color), profile.theme.selection.alpha);
      }
      const underlineColor = cells.underlineColorPacked(cellIndex);
      const decoration = cells.underlineStyle(cellIndex) | (cells.overline(cellIndex) ? 8 : 0);
      rowRectanglesChanged ||=
        scene.backgrounds[cellIndex] !== background ||
        scene.decorations[cellIndex] !== decoration ||
        ((scene.flags[cellIndex] ^ flags) & CellFlags.STRIKETHROUGH) !== 0 ||
        ((decoration !== 0 || (flags & CellFlags.STRIKETHROUGH) !== 0) && scene.foregrounds[cellIndex] !== foreground) ||
        ((decoration & 7) !== 0 && scene.underlineColors[cellIndex] !== underlineColor);
      scene.backgrounds[cellIndex] = background;
      scene.foregrounds[cellIndex] = foreground;
      scene.underlineColors[cellIndex] = underlineColor;
      scene.flags[cellIndex] = flags;
      scene.decorations[cellIndex] = decoration;

      const codepoint = cells.codepoint(cellIndex);
      if (codepoint !== 0 && codepoint !== 32 && (flags & CellFlags.INVISIBLE) === 0) {
        const grapheme = cells.graphemeLength(cellIndex) > 0 ? frame.model.grapheme(row, column) : null;
        const glyph = atlas.glyph(
          codepoint, grapheme, flags,
          grapheme !== null || !isNeighbourAware(codepoint) ||
            roomyAt(column, scene.cols, column + 1 < scene.cols && cellIsBlank(cells, cellIndex + 1), column > 0 && cellIsSymbol(cells, cellIndex - 1)),
        );
        writeWebGlGlyph(
          scene, profile, glyphIndex, glyph, foreground,
          ((flags & CellFlags.FAINT) !== 0 ? 0.5 : 1) * ((flags & CellFlags.BLINK) !== 0 ? -1 : 1),
          previousBackground !== background,
        );
      }
      previousBackground = background;
    }
    if (rowRectanglesChanged) scene.rectangleDirtyRows[row] = 1;
    rectanglesChanged ||= rowRectanglesChanged;
    const hadBlinkingCell = scene.blinkingRows[row] !== 0;
    if (hadBlinkingCell !== rowHasBlinkingCell) {
      scene.blinkingRowCount += rowHasBlinkingCell ? 1 : -1;
      scene.blinkingRows[row] = rowHasBlinkingCell ? 1 : 0;
    }
  }
  return rectanglesChanged;
}

function writeWebGlGlyph(
  scene: WebGlSceneState,
  profile: WebGlRendererProfile,
  index: number,
  glyph: WebGlGlyphEntry,
  foreground: number,
  alpha: number,
  clipLeft: boolean,
): void {
  let offsetX = glyph.originOffsetX;
  let width = glyph.width;
  let uvMinX = glyph.uvMinX;
  const uvMaxX = glyph.uvMaxX;
  const leftPadding = Math.max(0, Math.floor(((profile.metrics.font.letterSpacing ?? 0) * (profile.scale ?? 1)) / 2));
  if (clipLeft && offsetX < -leftPadding) {
    const clipped = Math.min(width, -leftPadding - offsetX);
    offsetX += clipped;
    width -= clipped;
    uvMinX += (glyph.uvMaxX - glyph.uvMinX) * (clipped / glyph.width);
  }
  scene.glyphAttributes[index] = offsetX;
  scene.glyphAttributes[index + 1] = glyph.originOffsetY;
  scene.glyphAttributes[index + 2] = width / scene.gridWidth;
  scene.glyphAttributes[index + 3] = glyph.height / scene.gridHeight;
  scene.glyphAttributes[index + 4] = uvMinX;
  scene.glyphAttributes[index + 5] = glyph.uvMinY;
  scene.glyphAttributes[index + 6] = uvMaxX - uvMinX;
  scene.glyphAttributes[index + 7] = glyph.uvMaxY - glyph.uvMinY;
  writeNormalizedPackedColor(scene.glyphAttributes, index + 8, foreground, alpha);
  scene.glyphAttributes[index + 12] = glyph.intrinsicColor ? 1 : glyph.exact ? 2 : 0;
}

export function buildWebGlBackgrounds(
  scene: WebGlSceneState,
  profile: WebGlRendererProfile,
  gl: WebGL2RenderingContext,
  buffer: WebGLBuffer | null,
  full: boolean,
): void {
  const vertices = scene.backgroundVertices;
  let first = vertices.count;
  let last = 0;
  if (full) {
    let count = 0;
    for (let row = 0; row < scene.rows; row++) {
      scene.rectangleRows[row] = count;
      count = buildWebGlBackgroundRow(scene, profile, row, vertices, count);
    }
    scene.rectangleRows[scene.rows] = count;
    vertices.count = count;
    first = 0;
    last = count;
  } else {
    for (let row = 0; row < scene.rows; row++) {
      if (!scene.rectangleDirtyRows[row]) continue;
      const start = scene.rectangleRows[row];
      const end = scene.rectangleRows[row + 1];
      const count = buildWebGlBackgroundRow(scene, profile, row, scene.rectangleScratch, 0);
      if (count !== end - start) {
        // Structural changes rebuild the compact stream; stable rows use range uploads.
        buildWebGlBackgrounds(scene, profile, gl, buffer, true);
        return;
      }
      vertices.attributes.set(scene.rectangleScratch.attributes.subarray(0, count * RECTANGLE_FLOATS), start * RECTANGLE_FLOATS);
      first = Math.min(first, start);
      last = Math.max(last, end);
    }
  }
  scene.rectangleDirtyRows.fill(0);
  const required = vertices.count * RECTANGLE_FLOATS * 4;
  if (!buffer || !required) return;
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  if (required > scene.backgroundGpuBytes || scene.backgroundGpuBytes > Math.max(required * 4, 4096)) {
    gl.bufferData(gl.ARRAY_BUFFER, vertices.attributes.subarray(0, vertices.count * RECTANGLE_FLOATS), gl.DYNAMIC_DRAW);
    scene.backgroundGpuBytes = required;
    scene.uploadedRectangleBytes += required;
  } else if (last > first) {
    const data = vertices.attributes.subarray(first * RECTANGLE_FLOATS, last * RECTANGLE_FLOATS);
    gl.bufferSubData(gl.ARRAY_BUFFER, first * RECTANGLE_FLOATS * 4, data);
    scene.uploadedRectangleBytes += data.byteLength;
  }
}

function buildWebGlBackgroundRow(
  scene: WebGlSceneState,
  profile: WebGlRendererProfile,
  row: number,
  vertices: RectangleVertices,
  count: number,
): number {
  const defaultBackground = packRgb(profile.theme.background);
  let runStart = -1;
  let runColor = defaultBackground;
  for (let column = 0; column <= scene.cols; column += 1) {
    const index = row * scene.cols + column;
    const color = column < scene.cols ? scene.backgrounds[index] : defaultBackground;
    if (color === runColor) continue;
    if (runStart >= 0 && runColor !== defaultBackground) {
      writeWebGlRectangle(scene, vertices, count++, runStart, row, column - runStart, 1, runColor, 1);
    }
    runStart = column;
    runColor = color;
  }
  for (let column = 0; column < scene.cols; column += 1) {
    const index = row * scene.cols + column;
    const flags = scene.flags[index];
    const decoration = scene.decorations[index];
    const underlineStyle = decoration & 7;
    if (underlineStyle !== 0) {
      const pixelLine = 1 / profile.metrics.deviceCellHeight;
      const patterned = underlineStyle >= 2;
      writeWebGlRectangle(scene, vertices, count++, column, row + (patterned ? 0.78 : 0.88), 1, Math.max(pixelLine, patterned ? 0.2 : 0.05), scene.underlineColors[index], 1, underlineStyle);
    }
    if ((flags & CellFlags.STRIKETHROUGH) !== 0) {
      writeWebGlRectangle(scene, vertices, count++, column, row + 0.5, 1, Math.max(1 / profile.metrics.deviceCellHeight, 0.05), scene.foregrounds[index], 1);
    }
    if ((decoration & 8) !== 0) {
      writeWebGlRectangle(scene, vertices, count++, column, row + 0.08, 1, Math.max(1 / profile.metrics.deviceCellHeight, 0.05), scene.foregrounds[index], 1);
    }
  }
  return count;
}

export function updateWebGlCursor(
  scene: WebGlSceneState,
  profile: WebGlRendererProfile | null,
  frame: WebGlRendererFrame,
  gl: WebGL2RenderingContext,
  buffer: WebGLBuffer | null,
): boolean {
  const vertices = scene.cursorVertices;
  vertices.count = 0;
  scene.blockCount = 0;
  if (!profile || !frame.cursorVisible) return uploadWebGlCursor(scene, gl, buffer);
  const cursor = frame.model.cursor();
  if (!cursor.visible || cursor.x < 0 || cursor.x >= scene.cols || cursor.y < 0 || cursor.y >= scene.rows) {
    return uploadWebGlCursor(scene, gl, buffer);
  }
  const color = packRgb(profile.theme.cursor);
  if (cursor.style === "bar") {
    writeWebGlRectangle(scene, vertices, 0, cursor.x, cursor.y, 0.12, 1, color, 1);
  } else if (cursor.style === "underline") {
    writeWebGlRectangle(scene, vertices, 0, cursor.x, cursor.y + 0.88, 1, 0.12, color, 1);
  } else {
    const at = cursor.y * scene.cols + cursor.x;
    const span = blockCursorSpan(cursor.x, scene.widths[at], scene.cols, cursor.x > 0 ? scene.widths[at - 1] : 1);
    writeWebGlRectangle(scene, vertices, 0, span.start, cursor.y, span.count, 1, color, 1);
    scene.blockColumn = span.start;
    scene.blockRow = cursor.y;
    scene.blockCount = span.count;
  }
  vertices.count = 1;
  return uploadWebGlCursor(scene, gl, buffer);
}

function uploadWebGlCursor(scene: WebGlSceneState, gl: WebGL2RenderingContext, buffer: WebGLBuffer | null): boolean {
  const vertices = scene.cursorVertices;
  const length = vertices.count * RECTANGLE_FLOATS;
  let changed = scene.uploadedCursorCount !== vertices.count;
  for (let index = 0; index < length && !changed; index++) changed = scene.uploadedCursor[index] !== vertices.attributes[index];
  if (!changed) return false;
  scene.uploadedCursorCount = vertices.count;
  if (length) {
    scene.uploadedCursor.set(vertices.attributes.subarray(0, length));
    if (buffer && vertices.count !== 0) {
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      gl.bufferData(gl.ARRAY_BUFFER, vertices.attributes.subarray(0, vertices.count * RECTANGLE_FLOATS), gl.DYNAMIC_DRAW);
    }
  }
  return true;
}

function writeWebGlRectangle(
  scene: WebGlSceneState,
  vertices: RectangleVertices,
  rectangle: number,
  x: number, y: number, width: number, height: number,
  color: number, alpha: number, decorationStyle = 0,
): void {
  const offset = rectangle * RECTANGLE_FLOATS;
  if (vertices.attributes.length < offset + RECTANGLE_FLOATS) {
    const capacity = nextPowerOfTwo(rectangle + 1);
    const expanded = new Float32Array(capacity * RECTANGLE_FLOATS);
    expanded.set(vertices.attributes);
    vertices.attributes = expanded;
  }
  vertices.attributes[offset] = x / scene.cols;
  vertices.attributes[offset + 1] = y / scene.rows;
  vertices.attributes[offset + 2] = width / scene.cols;
  vertices.attributes[offset + 3] = height / scene.rows;
  writeNormalizedPackedColor(vertices.attributes, offset + 4, color, alpha);
  vertices.attributes[offset + 8] = decorationStyle;
}
