/**
 * Adapted from xterm.js's GlyphRenderer, RectangleRenderer, and WebglRenderer.
 * Copyright (c) 2018 The xterm.js authors. MIT licensed.
 */

import { WebGlImages } from "./WebGlImages";
import {
  COLOR_FRAGMENT_SHADER,
  COLOR_VERTEX_SHADER,
  createGlyphVao,
  createProgram,
  createRectangleVao,
  GLYPH_FRAGMENT_SHADER,
  GLYPH_VERTEX_SHADER,
  type RendererResources,
  requiredBuffer,
  requiredUniform,
} from "./webGlShaders";

export function createRendererResources(
  gl: WebGL2RenderingContext,
): RendererResources {
  const colorProgramValue = createProgram(
    gl,
    COLOR_VERTEX_SHADER,
    COLOR_FRAGMENT_SHADER,
  );
  const glyphProgramValue = createProgram(
    gl,
    GLYPH_VERTEX_SHADER,
    GLYPH_FRAGMENT_SHADER,
  );
  const colorProjection = requiredUniform(
    gl,
    colorProgramValue,
    "u_projection",
  );
  const glyphProjection = requiredUniform(
    gl,
    glyphProgramValue,
    "u_projection",
  );
  const glyphResolution = requiredUniform(
    gl,
    glyphProgramValue,
    "u_resolution",
  );
  const glyphAtlas = requiredUniform(gl, glyphProgramValue, "u_atlas");
  const glyphColorAtlas = requiredUniform(
    gl,
    glyphProgramValue,
    "u_color_atlas",
  );
  const glyphTextBlinkVisible = requiredUniform(
    gl,
    glyphProgramValue,
    "u_text_blink_visible",
  );
  const glyphCursor = requiredUniform(gl, glyphProgramValue, "u_cursor");
  const glyphCursorText = requiredUniform(
    gl,
    glyphProgramValue,
    "u_cursor_text",
  );
  const glyphCursorBox = requiredUniform(gl, glyphProgramValue, "u_cursor_box");
  const glyphCells = requiredUniform(gl, glyphProgramValue, "u_cells");
  const glyphContrast = requiredUniform(gl, glyphProgramValue, "u_contrast");
  const glyphGamma = requiredUniform(gl, glyphProgramValue, "u_gamma");

  const backgroundBuffer = requiredBuffer(gl);
  const cursorBuffer = requiredBuffer(gl);
  const glyphBuffer = requiredBuffer(gl);
  const unitQuadBuffer = requiredBuffer(gl);
  gl.bindBuffer(gl.ARRAY_BUFFER, unitQuadBuffer);
  gl.bufferData(
    gl.ARRAY_BUFFER,
    new Float32Array([0, 0, 1, 0, 0, 1, 1, 1]),
    gl.STATIC_DRAW,
  );
  const elementBuffer = requiredBuffer(gl);
  gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, elementBuffer);
  gl.bufferData(
    gl.ELEMENT_ARRAY_BUFFER,
    new Uint8Array([0, 1, 2, 3]),
    gl.STATIC_DRAW,
  );
  const backgroundVao = createRectangleVao(
    gl,
    backgroundBuffer,
    unitQuadBuffer,
    elementBuffer,
  );
  const cursorVao = createRectangleVao(
    gl,
    cursorBuffer,
    unitQuadBuffer,
    elementBuffer,
  );
  const glyphVao = createGlyphVao(
    gl,
    glyphBuffer,
    unitQuadBuffer,
    elementBuffer,
  );

  return {
    images: new WebGlImages(gl),
    colorProgram: {
      value: colorProgramValue,
      projection: colorProjection,
    },
    glyphProgram: {
      value: glyphProgramValue,
      projection: glyphProjection,
      resolution: glyphResolution,
      atlas: glyphAtlas,
      colorAtlas: glyphColorAtlas,
      textBlinkVisible: glyphTextBlinkVisible,
      cursor: glyphCursor,
      cursorText: glyphCursorText,
      cursorBox: glyphCursorBox,
      cells: glyphCells,
      contrast: glyphContrast,
      gamma: glyphGamma,
    },
    backgroundVao,
    cursorVao,
    glyphVao,
    backgroundBuffer,
    cursorBuffer,
    glyphBuffer,
    buffers: [
      backgroundBuffer,
      cursorBuffer,
      glyphBuffer,
      unitQuadBuffer,
      elementBuffer,
    ],
    vaos: [backgroundVao, cursorVao, glyphVao],
    programs: [colorProgramValue, glyphProgramValue],
  };
}

export function deleteRendererResources(
  gl: WebGL2RenderingContext,
  resources: RendererResources,
): void {
  resources.images.dispose();
  for (const vao of resources.vaos) gl.deleteVertexArray(vao);
  for (const buffer of resources.buffers) gl.deleteBuffer(buffer);
  for (const program of resources.programs) gl.deleteProgram(program);
}

export function createTerminalContext(canvas: HTMLCanvasElement) {
  return canvas.getContext("webgl2", {
    alpha: false,
    antialias: false,
    depth: false,
    desynchronized: true,
    failIfMajorPerformanceCaveat: false,
    powerPreference: "low-power",
    // WebKitGTK can repaint an idle pane from a cleared back buffer
    // when compositing is disabled (for example after a split).
    preserveDrawingBuffer:
      /Linux/.test(navigator.userAgent) &&
      /AppleWebKit/.test(navigator.userAgent) &&
      !/Chrome|Chromium|Android/.test(navigator.userAgent),
    stencil: false,
  });
}
