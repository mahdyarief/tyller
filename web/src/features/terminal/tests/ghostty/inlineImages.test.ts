import { readFile } from "node:fs/promises";
import { TyllerGhostty } from "@tyller/ghostty-core/adapted";
import { readInlineImages } from "@tyller/ghostty-core/protocol";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { AdaptedGhosttyTerminalModel } from "../../ghostty/AdaptedGhosttyTerminalModel";
import { imageQuad } from "../../ghostty/gpu/imageGeometry";
import { WebGpuImages } from "../../ghostty/gpu/WebGpuImages";
import type { WebGpuSharedResources } from "../../ghostty/gpu/WebGpuSharedResources";
import { ghosttyWasmPath } from "../ghosttyWasmPath";

const enc = new TextEncoder();
const apc = (body: string) => `\x1b_G${body}\x1b\\`;
const grid = {
  cellWidth: 8,
  cellHeight: 16,
  viewport: { x: 0, y: 0, width: 160, height: 64 },
  shiftY: 0,
};
const image = apc("a=T,i=7,p=2,f=24,s=2,v=1,C=1,c=3,r=2;/wAAAP8A");

describe.each(["ghostty-vt", "ghostty-vt-scalar"])(
  "%s direct graphics",
  (artifact) => {
    let core: TyllerGhostty;
    beforeAll(async () => {
      core = await TyllerGhostty.loadBytes(
        Uint8Array.from(await readFile(ghosttyWasmPath(`${artifact}.wasm`)))
          .buffer,
      );
    });
    function create(gpu = false) {
      const model = new AdaptedGhosttyTerminalModel(core, {
        backend: gpu ? "ghostty-webgpu" : "ghostty-webgl",
        cols: 20,
        rows: 4,
      });
      model.setPixelSize(160, 64);
      return {
        model,
        write: (s: string) => model.write(enc.encode(s)),
        frame: () => {
          if (gpu) model.consumeGpuFrame();
          else model.consumeDamage();
          return model.inlineImages();
        },
      };
    }
    it.each([
      "f=100;iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAD0lEQVR4nGP4z8DwHwgbABB5A359Y87XAAAAAElFTkSuQmCC",
      "f=100,o=z;eJzrDPBz5+WS4mJgYOD19HAJAtJMQMzIwQYkvyjVdwEpfk8Xx5CKOck/zh/4IM8hzSBQyVxXm3zuOlCKwdPVz2WdU0ITAA+UEfA=",
      "f=32,o=z,s=2,v=1;eJz7z8DwHwgbABB4A34=",
    ])("decodes bounded static pixels %s", (payload) => {
      const { model, write, frame } = create();
      try {
        write(
          apc(
            "a=T,i=2,f=100;iVBORw0KGgoAAAANSUhEUgAACAAAAAEBCAYAAADsY0VGAAAAD0lEQVR4nGP4z8DwHwgbABB5A359Y87XAAAAAElFTkSuQmCC",
          ),
        );
        write(apc("a=T,i=3,f=32,o=z,s=2,v=1;eJz7z8DwHwgbABB4A30="));
        expect(frame()).toHaveLength(0);
        write(apc(`a=T,i=7,${payload}`));
        expect([...(frame()[0]?.bitmap.rgba ?? [])]).toEqual([
          255, 0, 0, 255, 0, 255, 0, 128,
        ]);
      } finally {
        model.dispose();
      }
    });
    it.each([false, true])(
      "tracks scroll, resize, replacement and deletion (gpu %s)",
      (gpu) => {
        const { model, write, frame } = create(gpu);
        write(`\x1b[2;4H${image.slice(0, -4)}`);
        expect(frame()).toHaveLength(0);
        write(image.slice(-4));
        const first = frame();
        expect(first[0]).toMatchObject({
          id: 7,
          placement: 2,
          col: 3,
          row: 1,
          width: 24,
          height: 32,
        });
        expect([...first[0].bitmap.rgba]).toEqual([
          255, 0, 0, 255, 0, 255, 0, 255,
        ]);
        expect([...imageQuad(first[0], grid)]).toEqual([
          ...new Float32Array([0.15, 0.25, 0.15, 0.5, 0, 0, 1, 1]),
        ]);
        write("\x1b[4;1H\n");
        expect(frame()[0].row).toBe(0);
        model.scrollTo(1);
        expect(frame()[0].row).toBe(1);
        model.scrollToBottom();
        model.resize(12, 4);
        model.setPixelSize(120, 80);
        expect(frame()[0]).toMatchObject({ width: 30, height: 40 });
        write("\x1b[?1049h");
        expect(frame()).toHaveLength(0);
        write("\x1b[?1049l");
        expect(frame()).toHaveLength(1);
        write(apc("a=T,i=7,p=2,f=32,s=1,v=1,C=1;AAD/gA=="));
        expect([...frame()[0].bitmap.rgba]).toEqual([0, 0, 255, 128]);
        write(apc("a=d,d=I,i=7"));
        expect(frame()).toHaveLength(0);
        model.dispose();
      },
    );
    it("reflows a pinned placement and isolates other replicas", () => {
      const { model, write, frame } = create();
      const other = create();
      write(`abcd${image}ef`);
      expect(frame()[0]).toMatchObject({ col: 4, row: 0 });
      expect(other.frame()).toHaveLength(0);
      model.resize(3, 4);
      expect(frame()[0]).toMatchObject({ col: 1, row: 1 });
      write("\x1bc");
      expect(frame()).toHaveLength(0);
      model.dispose();
      other.model.dispose();
    });
    it("rejects cancelled, indirect and invalid transfers, then accepts direct chunks", () => {
      const { model, write, frame } = create();
      write(`${image.slice(0, -2)}\x18`);
      for (const medium of ["f", "t", "s"])
        write(apc(`a=T,t=${medium},i=3,f=24,s=1,v=1;YWJj`));
      write(apc("a=T,i=1,f=24,s=4294967295,v=1;/wAA"));
      expect(frame()).toHaveLength(0);
      write(apc("a=t,i=4,f=24,s=2,v=1,m=1;/wAA") + apc("m=0;AP8A"));
      expect(frame()).toHaveLength(0);
      write(
        apc("a=p,i=4,p=5,x=1,w=1,c=2,r=1,z=-1,C=1") + apc("a=p,i=4,p=6,C=1"),
      );
      const list = frame();
      expect(list).toHaveLength(2);
      expect(list[0]).toMatchObject({ sx: 1, sw: 1, z: -1 });
      expect(list[0].bitmap).toBe(list[1].bitmap);
      model.dispose();
    });
    it("uploads RGBA and device-relative geometry to the WebGPU pass and retires the texture", () => {
      const { model, write, frame } = create(true);
      write(image);
      const images = frame();
      const upload = vi.fn(),
        uniform = vi.fn(),
        destroy = vi.fn();
      const device = {
        limits: { maxTextureDimension2D: 8192 },
        queue: { writeTexture: upload, writeBuffer: uniform },
        createShaderModule: vi.fn(),
        createRenderPipeline: () => ({ getBindGroupLayout: vi.fn() }),
        createTexture: () => ({ createView: vi.fn(), destroy }),
        createBuffer: () => ({ destroy: vi.fn() }),
        createBindGroup: vi.fn(),
      };
      const resources = {
        device,
        format: "bgra8unorm",
      } as unknown as WebGpuSharedResources;
      const pass = {
        draw: vi.fn(),
        setBindGroup: vi.fn(),
        setPipeline: vi.fn(),
      };
      vi.stubGlobal("GPUTextureUsage", { TEXTURE_BINDING: 1, COPY_DST: 2 });
      vi.stubGlobal("GPUBufferUsage", { UNIFORM: 1, COPY_DST: 2 });
      try {
        const draws = new WebGpuImages();
        expect(draws.update(images, resources)).toBe(true);
        expect(draws.update(images, resources)).toBe(false);
        for (const front of [false, true])
          draws.draw(
            pass as unknown as GPURenderPassEncoder,
            resources.device,
            grid,
            front,
          );
        expect(pass.draw).toHaveBeenCalledTimes(1);
        expect([...upload.mock.calls[0][1]]).toEqual([
          255, 0, 0, 255, 0, 255, 0, 255,
        ]);
        expect(uniform.mock.calls[0][2]).toEqual(imageQuad(images[0], grid));
        draws.update([], resources);
        expect(destroy).toHaveBeenCalledOnce();
      } finally {
        vi.unstubAllGlobals();
        model.dispose();
      }
    });
  },
);

it("drops hostile placement counts and invalid pixel spans", () => {
  expect(
    readInlineImages(new DataView(new ArrayBuffer(4)), 4, 257),
  ).toHaveLength(0);
  expect(
    readInlineImages(new DataView(new ArrayBuffer(80)), 4, 1),
  ).toHaveLength(0);
});
