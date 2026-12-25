import type { SkylineAtlasAllocator } from "./SkylineAtlasAllocator";

/** Words per `glyph_table` entry: rect xy, size wh, bearing xy, flags. */
export const GLYPH_ENTRY_WORDS = 4;
export const GLYPH_ENTRY_BYTES = GLYPH_ENTRY_WORDS * 4;
export const GLYPH_ENTRY_FLAG_COLOR = 1;
/** Coverage is final (cell-exact shapes): the shader applies no contrast. */
export const GLYPH_ENTRY_FLAG_EXACT = 2;
/**
 * The glyph may take two cells: this entry is the constrained form and the next entry the
 * roomy one. The shader picks the roomy one when the next cell is blank, the cell is not the
 * last column and the cell before is not a symbol (`GlyphPlacement.ts`).
 */
export const GLYPH_ENTRY_FLAG_NEIGHBOUR = 4;
/** A private-use symbol that is not a Powerline separator (see `isNonGraphicsSymbol`). */
export const GLYPH_ENTRY_FLAG_SYMBOL = 8;
/** `resolve()` result when nothing more fits even at the largest atlas. */
export const ATLAS_FULL = -1;

export const COVERAGE_SIZES = [1_024, 2_048, 4_096] as const;
export const COLOR_SIZES = [512, 1_024, 2_048] as const;
export const MIN_TABLE_ENTRIES = 1_024;
export const MAX_TABLE_ENTRIES = 65_536;

export type Retired = {
  readonly resource: { destroy(): void };
  readonly bytes: number;
};

export type Plane = {
  readonly format: "r8unorm" | "rgba8unorm";
  readonly sizes: readonly number[];
  step: number;
  texture: GPUTexture;
  view: GPUTextureView;
  readonly allocator: SkylineAtlasAllocator;
};

export function bytesPerTexel(plane: Plane): number {
  return plane.format === "r8unorm" ? 1 : 4;
}
