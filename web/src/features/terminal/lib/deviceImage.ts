export async function deviceClipboard(imageOnly = false): Promise<string | Blob> {
  // A trusted paste can temporarily enable read() even after explicit denial.
  const permission = await navigator.permissions
    ?.query({ name: "clipboard-read" as PermissionName })
    .catch(() => undefined);
  if (permission?.state === "denied") throw Error("Clipboard access denied");
  const clipboard = navigator.clipboard;
  if (!clipboard?.read) {
    if (imageOnly) throw Error("Clipboard image access is unavailable");
    return clipboard.readText();
  }
  const items = await clipboard.read();
  const text = items.find((item) => item.types.includes("text/plain"));
  if (!imageOnly && text) {
    const value = await (await text.getType("text/plain")).text();
    if (value) return value;
  }
  for (const item of items) {
    const type = item.types.find((type) => type.startsWith("image/"));
    if (type) return item.getType(type);
  }
  return "";
}

const limit = 20 * 1024 * 1024;

function checkImage(file: Blob) {
  if (!/^image\/(png|jpeg|webp)$/.test(file.type) || !file.size)
    throw Error("Paste a PNG, JPEG or WebP image.");
  if (file.size > limit) throw Error("Paste an image up to 20 MiB.");
}

export async function devicePng(file: Blob) {
  checkImage(file);
  if (file.type === "image/png") return file;
  const bitmap = await createImageBitmap(file);
  try {
    if (bitmap.width * bitmap.height > 16_777_216)
      throw Error("Paste an image up to 16 megapixels.");
    const canvas = document.createElement("canvas");
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    const context = canvas.getContext("2d");
    if (!context) throw Error("Could not convert the image.");
    context.drawImage(bitmap, 0, 0);
    const png = await new Promise<Blob | null>((resolve) =>
      canvas.toBlob(resolve, "image/png"),
    );
    if (!png) throw Error("Could not convert the image.");
    checkImage(png);
    return png;
  } finally {
    bitmap.close();
  }
}
