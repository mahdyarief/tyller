import { afterEach, expect, it, vi } from "vitest";
import { deviceClipboard } from "../../lib/deviceImage";

afterEach(() => {
  vi.unstubAllGlobals();
});
it.each(["image/png", "image/svg+xml"])(
  "prefers text from one snapshot with %s, unless image explicitly requested",
  async (type) => {
    const image = new Blob(["pixels"], { type });
    const getType = vi.fn(async (format: string) =>
      format === type
        ? image
        : { text: async (): Promise<string> => "mixed-text" },
    );
    const read = vi.fn(async () => [{ types: [type, "text/plain"], getType }]);
    vi.stubGlobal("navigator", { clipboard: { read } });
    expect(await deviceClipboard()).toBe("mixed-text");
    expect(read).toHaveBeenCalledOnce();
    expect(getType).toHaveBeenCalledExactlyOnceWith("text/plain");
    expect(await deviceClipboard(true)).toBe(image);
    expect(getType).toHaveBeenLastCalledWith(type);
  },
);

it("respects an explicit denial even if a paste gesture would allow read", async () => {
  const read = vi.fn(async () => []);
  const query = vi.fn(async () => ({ state: "denied" }));
  vi.stubGlobal("navigator", { permissions: { query }, clipboard: { read } });
  await expect(deviceClipboard()).rejects.toThrow("Clipboard access denied");
  expect(read).not.toHaveBeenCalled();
});

it("uses the browser's own permission gate when the descriptor is unsupported", async () => {
  const read = vi.fn(async () => []);
  const query = vi.fn(async () => { throw new TypeError(); });
  vi.stubGlobal("navigator", { permissions: { query }, clipboard: { read } });
  expect(await deviceClipboard()).toBe("");
  expect(read).toHaveBeenCalledOnce();
});
