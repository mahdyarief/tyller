import type { InlineBitmap, InlineImage } from "@tyller/ghostty-core/protocol";

const sources = new WeakMap<InlineBitmap, HTMLCanvasElement>();

export function paintImages(
  ctx: CanvasRenderingContext2D,
  images: readonly InlineImage[],
  w: number,
  h: number,
  front: boolean,
) {
  for (const p of images) {
    if (p.z >= 0 !== front) continue;
    const b = p.bitmap;
    let source = sources.get(b);
    if (!source) {
      source = document.createElement("canvas");
      source.width = b.width;
      source.height = b.height;
      const pixels = source.getContext("2d");
      if (!pixels) continue;
      const data = pixels.createImageData(b.width, b.height);
      data.data.set(b.rgba);
      pixels.putImageData(data, 0, 0);
      sources.set(b, source);
    }
    ctx.drawImage(
      source,
      p.sx,
      p.sy,
      p.sw,
      p.sh,
      p.col * w + p.offsetX,
      p.row * h + p.offsetY,
      p.width,
      p.height,
    );
  }
}
