import { expect, it, vi } from "vitest";
import { nativeImage, upload } from "./transfer";

const api = vi.hoisted(() => ({
  invoke: vi.fn(),
  ptyPasteImage: vi.fn(),
  fsReadBinary: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: api.invoke }));
vi.mock("@/core/bindings", () => ({ commands: api }));
it("frames one binary upload with its captured Space and generation", async () => {
  api.invoke.mockResolvedValue({ kind: "imageAdded", id: "opaque" });
  const scope = { spaceId: "空間", activationEpoch: 4 };
  const data = Uint8Array.of(137, 80, 78, 71, 10, 0);
  expect(await upload(scope, 3, new Blob([data]))).toBe("opaque");
  const [cmd, frame] = api.invoke.mock.calls[0];
  expect(cmd).toBe("coordinator_add_image");
  const i = frame.indexOf(10);
  expect(JSON.parse(new TextDecoder().decode(frame.slice(0, i)))).toEqual({
    ...scope,
    generation: 3,
  });
  expect(frame.slice(i + 1)).toEqual(data);
});
it("uses the existing local clipboard and binary reader only", async () => {
  api.ptyPasteImage.mockResolvedValue("fixture.png");
  api.fsReadBinary.mockResolvedValue({ kind: "binary", content: "YWJj" });
  expect((await nativeImage())?.type).toBe("image/png");
  expect((await nativeImage("fixture.webp"))?.type).toBe("image/webp");
  expect(api.ptyPasteImage).toHaveBeenCalledOnce();
  expect(api.fsReadBinary).toHaveBeenCalledWith("fixture.png", {
    kind: "local",
  });
});
