import type { InlineImage } from "@tyller/ghostty-core/protocol";
import type { ScreenUniformState } from "./ScreenUniform";

export type ImageGrid = Pick<
  ScreenUniformState,
  "cellWidth" | "cellHeight" | "viewport" | "shiftY"
>;

// Device-pixel coordinates, relative to the viewport set by the pane.
// Keep the unclipped rectangle so hardware clipping preserves the crop.
export function imageQuad(
  p: InlineImage,
  grid: ImageGrid,
): Float32Array<ArrayBuffer> {
  const { viewport: v, cellWidth, cellHeight, shiftY } = grid;
  const left = p.col * cellWidth + p.offsetX - (v.clipX ?? 0);
  const top = p.row * cellHeight + p.offsetY - (v.clipY ?? 0) - shiftY;
  return new Float32Array([
    left / v.width,
    top / v.height,
    p.width / v.width,
    p.height / v.height,
    p.sx / p.bitmap.width,
    p.sy / p.bitmap.height,
    p.sw / p.bitmap.width,
    p.sh / p.bitmap.height,
  ]);
}
