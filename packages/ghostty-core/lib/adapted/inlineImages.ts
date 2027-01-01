import type { TyllerGhosttyWasmExports } from "./types";

export type InlineBitmap = {
  width: number;
  height: number;
  rgba: Uint8Array<ArrayBuffer>;
};

export type InlineImage = {
  bitmap: InlineBitmap;
  id: number;
  placement: number;
  col: number;
  row: number;
  z: number;
  width: number;
  height: number;
  offsetX: number;
  offsetY: number;
  sx: number;
  sy: number;
  sw: number;
  sh: number;
};

const STRIDE = 76;
const LIMIT = 2 * 1024 * 1024;
export const NO_IMAGES: readonly InlineImage[] = [];

// A TVT image section starts with a count. WASM exposes that count
// separately. Both use KittyPlacementAbi and byte offsets into the view.
// Copy before another WASM allocation or the next receiver callback.
export function readInlineImages(
  view: DataView,
  start = 4,
  count = view.getUint32(0, true),
): readonly InlineImage[] {
  if (
    !count ||
    count > 256 ||
    start <= 0 ||
    start + count * STRIDE > view.byteLength
  )
    return NO_IMAGES;
  const images: InlineImage[] = [];
  const bitmaps = new Map<number, InlineBitmap>();
  let remaining = LIMIT;
  for (let i = 0; i < count; i++) {
    const base = start + i * STRIDE;
    const word = (index: number) => view.getUint32(base + 4 * index, true);
    const id = word(0),
      channels = word(1),
      w = word(2),
      h = word(3),
      ptr = word(4),
      length = word(5);
    if (
      (channels !== 3 && channels !== 4) ||
      !w ||
      !h ||
      w > 8192 ||
      h > 8192 ||
      w * h * channels !== length ||
      !ptr ||
      ptr + length > view.byteLength
    )
      continue;
    const width = word(9),
      height = word(10),
      sx = word(13),
      sy = word(14),
      sw = word(15),
      sh = word(16);
    if (
      !sw ||
      !sh ||
      sx + sw > w ||
      sy + sh > h ||
      !width ||
      !height ||
      width > 65536 ||
      height > 65536
    )
      continue;
    let bitmap = bitmaps.get(id);
    if (!bitmap) {
      if (length > remaining) continue;
      remaining -= length;
      const bytes = new Uint8Array(view.buffer, view.byteOffset + ptr, length);
      const rgba = new Uint8Array(w * h * 4);
      if (channels === 4) rgba.set(bytes);
      else
        for (let a = 0, b = 0; a < length; a += 3, b += 4) {
          rgba[b] = bytes[a];
          rgba[b + 1] = bytes[a + 1];
          rgba[b + 2] = bytes[a + 2];
          rgba[b + 3] = 255;
        }
      bitmap = { width: w, height: h, rgba };
      bitmaps.set(id, bitmap);
    }
    if (bitmap.width !== w || bitmap.height !== h) continue;
    images.push({
      bitmap,
      id,
      placement: word(17),
      col: word(6) | 0,
      row: word(7) | 0,
      z: word(8) | 0,
      width,
      height,
      offsetX: word(11),
      offsetY: word(12),
      sx,
      sy,
      sw,
      sh,
    });
  }
  return images.length ? images : NO_IMAGES;
}

export class InlineImages {
  current = NO_IMAGES;
  private revision = -1;
  private resets = -1;

  update(wasm: TyllerGhosttyWasmExports, handle: number) {
    const count = wasm.restty_kitty_placement_count(handle);
    if (!count) {
      this.clear();
      return;
    }
    const revision = wasm.restty_kitty_revision(handle);
    const resets = wasm.restty_render_reset_count(handle);
    if (this.revision === revision && this.resets === resets) return;
    this.revision = revision;
    this.resets = resets;
    this.current =
      wasm.restty_kitty_placement_stride() === STRIDE
        ? readInlineImages(
            new DataView(wasm.memory.buffer),
            wasm.restty_kitty_placements_ptr(handle),
            count,
          )
        : NO_IMAGES;
  }

  clear() {
    this.revision = -1;
    this.current = NO_IMAGES;
  }
}
