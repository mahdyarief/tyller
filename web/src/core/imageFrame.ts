/** Tauri raw image IPC. A single JSON line identifies the captured destination. */
export async function imageFrame(target: object, image: Blob) {
  const header = new TextEncoder().encode(`${JSON.stringify(target)}\n`);
  const frame = new Uint8Array(header.length + image.size);
  frame.set(header);
  frame.set(new Uint8Array(await image.arrayBuffer()), header.length);
  return frame;
}
