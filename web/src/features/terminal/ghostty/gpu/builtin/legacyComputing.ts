/**
 * The procedural glyphs that load on first use (`lazyGlyphs.ts`): geometric
 * corner triangles (U+25E2..U+25E5, U+25F8..U+25FF), sextants (U+1FB00..U+1FB3B),
 * octants (U+1CD00..U+1CDE5) and the parts of Symbols for Legacy Computing
 * (U+1FB3C..U+1FBEF) that terminal UIs actually draw with: smooth mosaics,
 * one-eighth bars, half shades, checkerboards, diagonal fills and quarter
 * circles. Geometry follows Ghostty's sprite font
 * (`draw/symbols_for_legacy_computing.zig`, `geometric_shapes.zig`, MIT).
 */
import type { BuiltinTools } from "./BuiltinTools";
import type { SpriteMask } from "./SpriteMask";
import type { SpriteSpec } from "./spriteSpec";

import {
  BL, BR, CELL_DIAGONALS, CORNER_DIAGONALS, type Corners, type Edge, LC, LL, LR, ML, MR, MOSAICS,
  OCTANTS, type Ring, TL, TR, UC, UL, UR, circle, cornerTriangle, edgeTriangle, invertMask,
} from "./legacyComputingTables";

export { invertMask };

// The shared drawing helpers arrive from `lazyGlyphs.ts` (`bindBuiltinTools`). Importing
// them here would make the bundler cut the modules that hold them into a third chunk,
// shared by the terminal and this file, instead of leaving them where the terminal is.
let SHADE_MEDIUM: BuiltinTools["SHADE_MEDIUM"];
let LINE_HEAVY: BuiltinTools["LINE_HEAVY"];
let LINE_LIGHT: BuiltinTools["LINE_LIGHT"];
let fillBlock: BuiltinTools["fillBlock"];
let fillFractions: BuiltinTools["fillFractions"];
let drawLines: BuiltinTools["drawLines"];
let diagonalUpperLeftToLowerRight: BuiltinTools["diagonalUpperLeftToLowerRight"];
let diagonalUpperRightToLowerLeft: BuiltinTools["diagonalUpperRightToLowerLeft"];
let signedArea: BuiltinTools["signedArea"];

export function bindBuiltinTools(tools: BuiltinTools): void {
  ({
    SHADE_MEDIUM,
    LINE_HEAVY,
    LINE_LIGHT,
    fillBlock,
    fillFractions,
    drawLines,
    diagonalUpperLeftToLowerRight,
    diagonalUpperRightToLowerLeft,
    signedArea,
  } = tools);
}


/**
 * `ring` moved inward by `distance` with mitered corners (exact for convex
 * shapes); null when the inset turns it inside out.
 */
function insetRing(ring: Ring, distance: number): number[] | null {
  const count = ring.length / 2;
  if (count < 3) return null;
  // With a y-down axis a positive area means the interior is right of travel.
  const side = signedArea(ring) >= 0 ? 1 : -1;
  const normals: number[] = [];
  for (let index = 0; index < count; index += 1) {
    const next = (index + 1) % count;
    const dx = ring[next * 2] - ring[index * 2];
    const dy = ring[next * 2 + 1] - ring[index * 2 + 1];
    const length = Math.hypot(dx, dy);
    if (length === 0) return null;
    normals.push((-dy * side) / length, (dx * side) / length);
  }
  const result: number[] = [];
  for (let index = 0; index < count; index += 1) {
    const before = ((index + count - 1) % count) * 2;
    const after = index * 2;
    const dot =
      normals[before] * normals[after] +
      normals[before + 1] * normals[after + 1];
    const scale = distance / (1 + dot);
    result.push(
      ring[index * 2] + (normals[before] + normals[after]) * scale,
      ring[index * 2 + 1] + (normals[before + 1] + normals[after + 1]) * scale,
    );
  }
  // A collapsed inset has turned inside out: some edge now runs backwards.
  for (let index = 0; index < count; index += 1) {
    const next = (index + 1) % count;
    const before =
      (ring[next * 2] - ring[index * 2]) *
        (result[next * 2] - result[index * 2]) +
      (ring[next * 2 + 1] - ring[index * 2 + 1]) *
        (result[next * 2 + 1] - result[index * 2 + 1]);
    if (before <= 0) return null;
  }
  return result;
}

/**
 * Fills a closed outline of the given weight lying inside `ring`; a shape too
 * small to have an inside is filled solid.
 */
export function outlineRing(
  mask: SpriteMask,
  ring: Ring,
  thickness: number,
): void {
  const inner = insetRing(ring, thickness);
  mask.fill(ring, inner ? [inner] : []);
}

export function drawGeometricShape(
  mask: SpriteMask,
  spec: SpriteSpec,
  codepoint: number,
): void {
  const { width: w, height: h, thickness } = spec;
  switch (codepoint) {
    case 0x25e2:
      mask.fill(cornerTriangle("br", w, h));
      return;
    case 0x25e3:
      mask.fill(cornerTriangle("bl", w, h));
      return;
    case 0x25e4:
      mask.fill(cornerTriangle("tl", w, h));
      return;
    case 0x25e5:
      mask.fill(cornerTriangle("tr", w, h));
      return;
    case 0x25f8:
      outlineRing(mask, cornerTriangle("tl", w, h), thickness);
      return;
    case 0x25f9:
      outlineRing(mask, cornerTriangle("tr", w, h), thickness);
      return;
    case 0x25fa:
      outlineRing(mask, cornerTriangle("bl", w, h), thickness);
      return;
    case 0x25ff:
      outlineRing(mask, cornerTriangle("br", w, h), thickness);
      return;
  }
}

export function drawSextant(
  mask: SpriteMask,
  spec: SpriteSpec,
  codepoint: number,
): void {
  const index = codepoint - 0x1fb00;
  // The block skips the patterns that are plain halves and the full cell.
  const bits = index + Math.floor(index / 0x14) + 1;
  const third = 1 / 3;
  if (bits & 1) fillFractions(mask, spec, 0, 0.5, 0, third);
  if (bits & 2) fillFractions(mask, spec, 0.5, 1, 0, third);
  if (bits & 4) fillFractions(mask, spec, 0, 0.5, third, 2 * third);
  if (bits & 8) fillFractions(mask, spec, 0.5, 1, third, 2 * third);
  if (bits & 16) fillFractions(mask, spec, 0, 0.5, 2 * third, 1);
  if (bits & 32) fillFractions(mask, spec, 0.5, 1, 2 * third, 1);
}

export function drawOctant(
  mask: SpriteMask,
  spec: SpriteSpec,
  codepoint: number,
): void {
  const bits = OCTANTS[codepoint - 0x1cd00];
  for (let octant = 0; octant < 8; octant += 1) {
    if ((bits & (1 << octant)) === 0) continue;
    const row = octant >> 1;
    const left = (octant & 1) === 0;
    fillFractions(
      mask,
      spec,
      left ? 0 : 0.5,
      left ? 0.5 : 1,
      row / 4,
      (row + 1) / 4,
    );
  }
}

function drawMosaic(
  mask: SpriteMask,
  spec: SpriteSpec,
  codepoint: number,
): void {
  const { width: w, height: h } = spec;
  const bits = MOSAICS[codepoint - 0x1fb3c];
  const upper = h / 3;
  const lower = (2 * h) / 3;
  const center = w / 2;
  const vertices: ReadonlyArray<readonly [number, number]> = [
    [0, 0],
    [0, upper],
    [0, lower],
    [0, h],
    [center, h],
    [w, h],
    [w, lower],
    [w, upper],
    [w, 0],
    [center, 0],
  ];
  const ring: number[] = [];
  for (let index = 0; index < vertices.length; index += 1) {
    if (bits & (1 << index)) ring.push(vertices[index][0], vertices[index][1]);
  }
  mask.fill(ring);
}

function drawEdgeTriangle(
  mask: SpriteMask,
  spec: SpriteSpec,
  edge: Edge,
  inverted: boolean,
): void {
  mask.fill(edgeTriangle(edge, spec));
  if (inverted) invertMask(mask);
}

function checkerboard(mask: SpriteMask, spec: SpriteSpec, parity: number) {
  const { width: w, height: h } = spec;
  const columns = 4;
  const rows = Math.round(4 * (h / w));
  for (let x = 0; x < columns; x += 1) {
    const x0 = Math.floor((w * x) / columns);
    const x1 = Math.floor((w * (x + 1)) / columns);
    for (let y = 0; y < rows; y += 1) {
      const y0 = Math.floor((h * y) / rows);
      const y1 = Math.floor((h * (y + 1)) / rows);
      if ((x + y) % 2 === parity) mask.box(x0, y0, x1, y1);
    }
  }
}

/** Diagonal hatching across the cell, clipped to it. */
function hatch(mask: SpriteMask, spec: SpriteSpec, descending: boolean) {
  const { width: w, height: h, thickness } = spec;
  const count = Math.floor(w / (2 * thickness));
  if (count === 0) return;
  const stride = Math.round(w / count);
  for (let index = 0; index <= count * 2; index += 1) {
    const offset = (index - count) * stride;
    if (descending) mask.line(offset, 0, w + offset, h, thickness);
    else mask.line(w + offset, 0, offset, h, thickness);
  }
}

function cornerDiagonals(
  mask: SpriteMask,
  spec: SpriteSpec,
  corners: Corners,
): void {
  const { width: w, height: h, thickness } = spec;
  const centerX = (w >> 1) + (w % 2);
  const centerY = (h >> 1) + (h % 2);
  if (corners & TL) mask.line(centerX, 0, 0, centerY, thickness);
  if (corners & TR) mask.line(centerX, 0, w, centerY, thickness);
  if (corners & BL) mask.line(centerX, h, 0, centerY, thickness);
  if (corners & BR) mask.line(centerX, h, w, centerY, thickness);
}

export function drawLegacyComputing(
  mask: SpriteMask,
  spec: SpriteSpec,
  codepoint: number,
): void {
  const { width: w, height: h, thickness } = spec;
  if (codepoint <= 0x1fb67) {
    drawMosaic(mask, spec, codepoint);
    return;
  }
  if (codepoint <= 0x1fb6f) {
    const edges: readonly Edge[] = ["left", "top", "right", "bottom"];
    const index = codepoint - 0x1fb68;
    drawEdgeTriangle(mask, spec, edges[index % 4], index < 4);
    return;
  }
  if (codepoint <= 0x1fb75) {
    // Vertical one-eighth bars, second to seventh column.
    const n = codepoint + 1 - 0x1fb70;
    fillFractions(mask, spec, n / 8, (n + 1) / 8, 0, 1);
    return;
  }
  if (codepoint <= 0x1fb7b) {
    const n = codepoint + 1 - 0x1fb76;
    fillFractions(mask, spec, 0, 1, n / 8, (n + 1) / 8);
    return;
  }
  switch (codepoint) {
    case 0x1fb7c:
      fillBlock(mask, spec, "left", "top", 1 / 8, 1);
      fillBlock(mask, spec, "left", "bottom", 1, 1 / 8);
      return;
    case 0x1fb7d:
      fillBlock(mask, spec, "left", "top", 1 / 8, 1);
      fillBlock(mask, spec, "left", "top", 1, 1 / 8);
      return;
    case 0x1fb7e:
      fillBlock(mask, spec, "right", "top", 1 / 8, 1);
      fillBlock(mask, spec, "left", "top", 1, 1 / 8);
      return;
    case 0x1fb7f:
      fillBlock(mask, spec, "right", "top", 1 / 8, 1);
      fillBlock(mask, spec, "left", "bottom", 1, 1 / 8);
      return;
    case 0x1fb80:
      fillBlock(mask, spec, "left", "top", 1, 1 / 8);
      fillBlock(mask, spec, "left", "bottom", 1, 1 / 8);
      return;
    case 0x1fb81:
      for (const row of [0, 2, 4, 7]) {
        fillFractions(mask, spec, 0, 1, row / 8, (row + 1) / 8);
      }
      return;
    case 0x1fb82:
    case 0x1fb83:
    case 0x1fb84:
    case 0x1fb85:
    case 0x1fb86:
      // Upper one quarter, three eighths, five eighths, three quarters,
      // seven eighths.
      fillBlock(
        mask,
        spec,
        "left",
        "top",
        1,
        [2, 3, 5, 6, 7][codepoint - 0x1fb82] / 8,
      );
      return;
    case 0x1fb87:
    case 0x1fb88:
    case 0x1fb89:
    case 0x1fb8a:
    case 0x1fb8b:
      fillBlock(
        mask,
        spec,
        "right",
        "top",
        [2, 3, 5, 6, 7][codepoint - 0x1fb87] / 8,
        1,
      );
      return;
    case 0x1fb8c:
      fillBlock(mask, spec, "left", "top", 1 / 2, 1, SHADE_MEDIUM);
      return;
    case 0x1fb8d:
      fillBlock(mask, spec, "right", "top", 1 / 2, 1, SHADE_MEDIUM);
      return;
    case 0x1fb8e:
      fillBlock(mask, spec, "left", "top", 1, 1 / 2, SHADE_MEDIUM);
      return;
    case 0x1fb8f:
      fillBlock(mask, spec, "left", "bottom", 1, 1 / 2, SHADE_MEDIUM);
      return;
    case 0x1fb90:
      mask.box(0, 0, w, h, SHADE_MEDIUM);
      return;
    case 0x1fb91:
      mask.box(0, 0, w, h, SHADE_MEDIUM);
      fillBlock(mask, spec, "left", "top", 1, 1 / 2);
      return;
    case 0x1fb92:
      mask.box(0, 0, w, h, SHADE_MEDIUM);
      fillBlock(mask, spec, "left", "bottom", 1, 1 / 2);
      return;
    case 0x1fb93:
      return; // Unassigned code point; draws nothing.
    case 0x1fb94:
      mask.box(0, 0, w, h, SHADE_MEDIUM);
      fillBlock(mask, spec, "right", "top", 1 / 2, 1);
      return;
    case 0x1fb95:
      checkerboard(mask, spec, 0);
      return;
    case 0x1fb96:
      checkerboard(mask, spec, 1);
      return;
    case 0x1fb97:
      mask.box(0, h >> 2, w, (2 * h) >> 2);
      mask.box(0, (3 * h) >> 2, w, h);
      return;
    case 0x1fb98:
      hatch(mask, spec, true);
      return;
    case 0x1fb99:
      hatch(mask, spec, false);
      return;
    case 0x1fb9a:
      mask.fill(edgeTriangle("top", spec));
      mask.fill(edgeTriangle("bottom", spec));
      return;
    case 0x1fb9b:
      mask.fill(edgeTriangle("left", spec));
      mask.fill(edgeTriangle("right", spec));
      return;
    case 0x1fb9c:
      mask.fill(cornerTriangle("tl", w, h), [], SHADE_MEDIUM);
      return;
    case 0x1fb9d:
      mask.fill(cornerTriangle("tr", w, h), [], SHADE_MEDIUM);
      return;
    case 0x1fb9e:
      mask.fill(cornerTriangle("br", w, h), [], SHADE_MEDIUM);
      return;
    case 0x1fb9f:
      mask.fill(cornerTriangle("bl", w, h), [], SHADE_MEDIUM);
      return;
    case 0x1fbaf:
      drawLines(mask, spec, LINE_HEAVY, LINE_LIGHT, LINE_HEAVY, LINE_LIGHT);
      return;
    case 0x1fbbd:
      diagonalUpperRightToLowerLeft(mask, spec);
      diagonalUpperLeftToLowerRight(mask, spec);
      invertMask(mask);
      return;
    case 0x1fbbe:
      cornerDiagonals(mask, spec, BR);
      invertMask(mask);
      return;
    case 0x1fbbf:
      cornerDiagonals(mask, spec, TL | TR | BL | BR);
      invertMask(mask);
      return;
    case 0x1fbce:
      fillBlock(mask, spec, "left", "top", 2 / 3, 1);
      return;
    case 0x1fbcf:
      fillBlock(mask, spec, "left", "top", 1 / 3, 1);
      return;
    case 0x1fbe0:
      circle(mask, spec, UC, false);
      return;
    case 0x1fbe1:
      circle(mask, spec, MR, false);
      return;
    case 0x1fbe2:
      circle(mask, spec, LC, false);
      return;
    case 0x1fbe3:
      circle(mask, spec, ML, false);
      return;
    case 0x1fbe4:
      fillBlock(mask, spec, "center", "top", 0.5, 0.5);
      return;
    case 0x1fbe5:
      fillBlock(mask, spec, "center", "bottom", 0.5, 0.5);
      return;
    case 0x1fbe6:
      fillBlock(mask, spec, "left", "middle", 0.5, 0.5);
      return;
    case 0x1fbe7:
      fillBlock(mask, spec, "right", "middle", 0.5, 0.5);
      return;
    case 0x1fbe8:
      circle(mask, spec, UC, true);
      return;
    case 0x1fbe9:
      circle(mask, spec, MR, true);
      return;
    case 0x1fbea:
      circle(mask, spec, LC, true);
      return;
    case 0x1fbeb:
      circle(mask, spec, ML, true);
      return;
    case 0x1fbec:
      circle(mask, spec, UR, true);
      return;
    case 0x1fbed:
      circle(mask, spec, LL, true);
      return;
    case 0x1fbee:
      circle(mask, spec, LR, true);
      return;
    case 0x1fbef:
      circle(mask, spec, UL, true);
      return;
  }
  if (codepoint >= 0x1fba0 && codepoint <= 0x1fbae) {
    cornerDiagonals(mask, spec, CORNER_DIAGONALS[codepoint - 0x1fba0]);
    return;
  }
  if (codepoint >= 0x1fbd0 && codepoint <= 0x1fbdf) {
    const chain = CELL_DIAGONALS[codepoint - 0x1fbd0];
    for (let index = 0; index + 1 < chain.length; index += 1) {
      mask.line(
        chain[index][0] * w,
        chain[index][1] * h,
        chain[index + 1][0] * w,
        chain[index + 1][1] * h,
        thickness,
      );
    }
  }
}
