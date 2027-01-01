/**
 * Adapted from xterm.js's GlyphRenderer, RectangleRenderer, and WebglRenderer.
 * Copyright (c) 2018 The xterm.js authors. MIT licensed.
 */

import { DWRITE_GAMMA_RATIOS } from "../gpu/textContrast";
import type { WebGlCellModel } from "./WebGlCellModel";
import type { WebGlGlyphAtlas } from "./WebGlGlyphAtlas";
import type { WebGlRectangles } from "./WebGlRectangles";
import type { WebGlRendererProfile } from "./webGlRendererModel";
import {
  PROJECTION_MATRIX,
  type Program,
  type RendererResources,
} from "./webGlShaders";

/** Draws one whole frame: backgrounds, cursor, then every glyph as one instanced call. */
export function drawWebGlFrame(
  gl: WebGL2RenderingContext,
  resources: RendererResources,
  profile: WebGlRendererProfile,
  atlas: WebGlGlyphAtlas,
  cells: WebGlCellModel,
  rectangles: WebGlRectangles,
  glyphInstances: number,
  /** Rows of the backing store below the grid. */
  viewportBottom: number,
  textBlinkVisible: boolean,
): void {
  const background = profile.theme.background;
  gl.disable(gl.DEPTH_TEST);
  gl.disable(gl.STENCIL_TEST);
  gl.clearColor(
    background[0] / 255,
    background[1] / 255,
    background[2] / 255,
    1,
  );
  gl.clear(gl.COLOR_BUFFER_BIT);

  gl.disable(gl.BLEND);
  drawRectangles(
    gl,
    resources.colorProgram,
    resources.backgroundVao,
    rectangles.background.count,
  );
  drawRectangles(
    gl,
    resources.colorProgram,
    resources.cursorVao,
    rectangles.cursor.count,
  );

  gl.enable(gl.BLEND);
  gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
  const grid = {
    cellWidth: profile.metrics.deviceCellWidth,
    cellHeight: profile.metrics.deviceCellHeight,
    viewport: { x: 0, y: 0, width: cells.gridWidth, height: cells.gridHeight },
    shiftY: 0,
  };
  resources.images.draw(grid, false);
  gl.useProgram(resources.glyphProgram.value);
  gl.bindVertexArray(resources.glyphVao);
  gl.uniformMatrix4fv(
    resources.glyphProgram.projection,
    false,
    PROJECTION_MATRIX,
  );
  gl.uniform2f(
    resources.glyphProgram.resolution,
    cells.gridWidth,
    cells.gridHeight,
  );
  atlas.bindAndUpload();
  gl.uniform1i(resources.glyphProgram.atlas, 0);
  gl.uniform1i(resources.glyphProgram.colorAtlas, 1);
  gl.uniform1i(
    resources.glyphProgram.textBlinkVisible,
    textBlinkVisible ? 1 : 0,
  );
  gl.uniform4f(
    resources.glyphProgram.cursor,
    rectangles.blockColumn,
    rectangles.blockRow,
    rectangles.blockCount,
    rectangles.blockCount > 0 ? 1 : 0,
  );
  const text = profile.theme.cursorText;
  gl.uniform3f(
    resources.glyphProgram.cursorText,
    text[0] / 255,
    text[1] / 255,
    text[2] / 255,
  );
  const { deviceCellWidth: cellWidth, deviceCellHeight: cellHeight } =
    profile.metrics;
  // gl_FragCoord includes the viewport's bottom offset, while the box uses
  // top-down coordinates after the shader flips Y against the grid height.
  gl.uniform4f(
    resources.glyphProgram.cursorBox,
    rectangles.blockColumn * cellWidth,
    rectangles.blockRow * cellHeight - viewportBottom,
    (rectangles.blockColumn + rectangles.blockCount) * cellWidth,
    (rectangles.blockRow + 1) * cellHeight - viewportBottom,
  );
  gl.uniform2f(resources.glyphProgram.cells, cells.cols, cells.rows);
  gl.uniform2f(
    resources.glyphProgram.contrast,
    profile.contrast.enhancedContrast,
    profile.contrast.alphaCorrection,
  );
  gl.uniform4fv(resources.glyphProgram.gamma, DWRITE_GAMMA_RATIOS);
  gl.drawElementsInstanced(
    gl.TRIANGLE_STRIP,
    4,
    gl.UNSIGNED_BYTE,
    0,
    glyphInstances,
  );
  resources.images.draw(grid, true);
}

function drawRectangles(
  gl: WebGL2RenderingContext,
  program: Program,
  vao: WebGLVertexArrayObject,
  count: number,
): void {
  if (count === 0) return;
  gl.useProgram(program.value);
  gl.bindVertexArray(vao);
  gl.uniformMatrix4fv(program.projection, false, PROJECTION_MATRIX);
  gl.drawElementsInstanced(gl.TRIANGLE_STRIP, 4, gl.UNSIGNED_BYTE, 0, count);
}
