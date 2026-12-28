const limit = 2 * 1024 * 1024;

function chooseFormat(pixels: Uint8ClampedArray) {
  const colors = new Set<number>();
  for (let i = 0; i < pixels.length; i += 4) {
    if (pixels[i + 3] !== 255) return "image/png";
    if (colors.size <= 256)
      colors.add((pixels[i] << 16) | (pixels[i + 1] << 8) | pixels[i + 2]);
  }
  return colors.size <= 256 ? "image/png" : "image/jpeg";
}

export async function encode(file: Blob) {
  if (!/^image\/(png|jpeg|webp)$/.test(file.type) || !file.size) throw Error();
  const bitmap = await createImageBitmap(file);
  const canvas = document.createElement("canvas");
  try {
    let scale = Math.min(1, 2048 / Math.max(bitmap.width, bitmap.height));
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context || !bitmap.width || !bitmap.height) throw Error();
    let format: string | undefined;
    for (let i = 0; i < 5; i++) {
      canvas.width = Math.max(1, Math.floor(bitmap.width * scale));
      canvas.height = Math.max(1, Math.floor(bitmap.height * scale));
      const { width, height } = canvas;
      context.drawImage(bitmap, 0, 0, width, height);
      format ??= chooseFormat(context.getImageData(0, 0, width, height).data);
      const blob = await new Promise<Blob | null>((resolve) =>
        canvas.toBlob(resolve, format, 0.88),
      );
      if (!blob?.size) throw Error();
      if (blob.size <= limit) return blob;
      scale *= Math.min(0.85, 0.95 * Math.sqrt(limit / blob.size));
    }
    throw Error("large");
  } finally {
    bitmap.close();
    canvas.width = canvas.height = 0;
  }
}
