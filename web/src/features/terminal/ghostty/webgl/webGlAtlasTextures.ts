/**
 * Adapted from xterm.js's TextureAtlas.
 * Copyright (c) 2017-2019 The xterm.js authors. MIT licensed.
 */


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
