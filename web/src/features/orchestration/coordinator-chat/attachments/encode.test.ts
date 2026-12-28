// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { encode } from "./encode";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
function canvas(transparent = false, few = false) {
  const close = vi.fn();
  vi.stubGlobal("createImageBitmap", async () => ({
    width: 4096,
    height: 2048,
    close,
  }));
  const drawImage = vi.fn();
  const data = new Uint8ClampedArray(4096);
  for (let i = 0; i < 1024; i++) {
    data.set([i % 256, few ? 0 : i >> 8, 10, 255], 4 * i);
  }
  if (transparent) data[data.length - 1] = 0;
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    drawImage,
    getImageData: () => ({ data }),
  } as unknown as ReturnType<HTMLCanvasElement["getContext"]>);
  const toBlob = vi
    .spyOn(HTMLCanvasElement.prototype, "toBlob")
    .mockImplementation((cb, type) => cb(new Blob(["resized"], { type })));
  return { toBlob, close, drawImage };
}
const file = new Blob(["encoded"], { type: "image/webp" });
it.each([
  [true, false, "image/png"],
  [false, true, "image/png"],
  [false, false, "image/jpeg"],
] as const)(
  "scales and re-encodes WebP with alpha=%s palette=%s as %s",
  async (alpha, few, format) => {
    const { drawImage, close } = canvas(alpha, few);
    expect((await encode(file)).type).toBe(format);
    expect(drawImage).toHaveBeenCalledWith(expect.anything(), 0, 0, 2048, 1024);
    expect(close).toHaveBeenCalledOnce();
  },
);
it("shrinks again for the byte limit and releases failed bitmaps", async () => {
  const { drawImage, toBlob, close } = canvas();
  toBlob.mockImplementationOnce((cb) =>
    cb(new Blob([new Uint8Array(2097153)])),
  );
  expect((await encode(file)).size).toBeLessThanOrEqual(2097152);
  expect(drawImage.mock.calls[1][3]).toBeLessThan(2048);
  toBlob.mockImplementation((cb) => cb(null));
  await expect(encode(file)).rejects.toThrow();
  expect(close).toHaveBeenCalledTimes(2);
});
