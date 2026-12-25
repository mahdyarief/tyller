export const ATLAS_SIZE = 1_024;
export const COLOR_ATLAS_SIZE = 512;
export const RASTER_SIZE = 256;
export const GLYPH_PADDING = 2;

export type WebGlGlyphEntry = {
  readonly originOffsetX: number;
  readonly originOffsetY: number;
  readonly width: number;
  readonly height: number;
  readonly uvMinX: number;
  readonly uvMinY: number;
  readonly uvMaxX: number;
  readonly uvMaxY: number;
  readonly intrinsicColor: boolean;
  /** Coverage is final (cell-exact shapes): no text contrast may reshape it. */
  readonly exact: boolean;
};

export type DirtyRectangle = {
  left: number;
  top: number;
  right: number;
  bottom: number;
};

export const NULL_GLYPH: WebGlGlyphEntry = {
  originOffsetX: 0,
  originOffsetY: 0,
  width: 0,
  height: 0,
  uvMinX: 0,
  uvMinY: 0,
  uvMaxX: 0,
  uvMaxY: 0,
  intrinsicColor: false,
  exact: false,
};

export function initAtlasTextures(
  gl: WebGL2RenderingContext,
): { coverageTexture: WebGLTexture; colorTexture: WebGLTexture } {
  const coverageTexture = gl.createTexture();
  const colorTexture = gl.createTexture();
  if (!coverageTexture || !colorTexture) {
    if (coverageTexture) gl.deleteTexture(coverageTexture);
    if (colorTexture) gl.deleteTexture(colorTexture);
    throw new Error("Failed to allocate the WebGL glyph atlas");
  }
  gl.bindTexture(gl.TEXTURE_2D, coverageTexture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, ATLAS_SIZE, ATLAS_SIZE, 0, gl.RED, gl.UNSIGNED_BYTE, null);
  gl.bindTexture(gl.TEXTURE_2D, colorTexture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(4));
  return { coverageTexture, colorTexture };
}

export function uploadAtlasSubImage(
  gl: WebGL2RenderingContext,
  atlasSize: number,
  dirty: DirtyRectangle,
  format: number,
  pixels: Uint8Array,
): number {
  const width = dirty.right - dirty.left;
  const height = dirty.bottom - dirty.top;
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  gl.pixelStorei(gl.UNPACK_ROW_LENGTH, atlasSize);
  gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, dirty.left);
  gl.pixelStorei(gl.UNPACK_SKIP_ROWS, dirty.top);
  gl.texSubImage2D(gl.TEXTURE_2D, 0, dirty.left, dirty.top, width, height, format, gl.UNSIGNED_BYTE, pixels);
  return width * height;
}

export function clearAtlasTexture(
  gl: WebGL2RenderingContext,
  texture: WebGLTexture,
  internalFormat: number,
  size: number,
  format: number,
): void {
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texImage2D(gl.TEXTURE_2D, 0, internalFormat, size, size, 0, format, gl.UNSIGNED_BYTE, null);
}

export function mergeDirty(
  current: DirtyRectangle | null,
  x: number,
  y: number,
  width: number,
  height: number,
): DirtyRectangle {
  if (!current) {
    return { left: x, top: y, right: x + width, bottom: y + height };
  }
  current.left = Math.min(current.left, x);
  current.top = Math.min(current.top, y);
  current.right = Math.max(current.right, x + width);
  current.bottom = Math.max(current.bottom, y + height);
  return current;
}
