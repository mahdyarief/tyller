import { SkylineAtlasAllocator } from "./SkylineAtlasAllocator";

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

/**

export function bytesPerTexel(plane: Plane): number {
  return plane.format === "r8unorm" ? 1 : 4;
}

export function createAtlasPlane(
  device: GPUDevice,
  format: Plane["format"],
  allSizes: readonly number[],
  label: string,
): Plane {
  const limit = device.limits?.maxTextureDimension2D ?? 8_192;
  const sizes = allSizes.filter((size) => size <= limit);
  const size = sizes[0] ?? allSizes[0];
  const texture = device.createTexture({
    label: `Tyller terminal glyph ${label} atlas`,
    size: [size, size],
    format,
    usage: GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC | GPUTextureUsage.TEXTURE_BINDING,
  });
  try {
    return {
      format,
      sizes: sizes.length > 0 ? sizes : [size],
      step: 0,
      texture,
      view: texture.createView(),
      allocator: new SkylineAtlasAllocator(size, size),
    };
  } catch (error) {
    texture.destroy();
    throw error;
  }
}

export function growAtlasPlane(
  device: GPUDevice,
  plane: Plane,
  retire: (resource: { destroy(): void }, bytes: number) => void,
): boolean {
  if (plane.step + 1 >= plane.sizes.length) return false;
  const previousSize = plane.allocator.width;
  const size = plane.sizes[plane.step + 1];
  const texture = device.createTexture({
    label: `Tyller terminal glyph ${plane.format === "r8unorm" ? "coverage" : "color"} atlas`,
    size: [size, size],
    format: plane.format,
    usage: GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC | GPUTextureUsage.TEXTURE_BINDING,
  });
  let view: GPUTextureView;
  try {
    view = texture.createView();
    const encoder = device.createCommandEncoder({ label: "Tyller terminal glyph atlas growth" });
    encoder.copyTextureToTexture({ texture: plane.texture }, { texture }, [previousSize, previousSize, 1]);
    device.queue.submit([encoder.finish()]);
  } catch (error) {
    texture.destroy();
    throw error;
  }
  retire(plane.texture, previousSize * previousSize * bytesPerTexel(plane));
  plane.texture = texture;
  plane.view = view;
  plane.step += 1;
  plane.allocator.grow(size, size);
  return true;
}
