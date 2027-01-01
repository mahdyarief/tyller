import {
  type InlineBitmap,
  type InlineImage,
  NO_IMAGES,
} from "@tyller/ghostty-core/protocol";
import { type ImageGrid, imageQuad } from "./imageGeometry";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";

const CODE = `
struct Rect { dest: vec4f, crop: vec4f }
struct Output { @builtin(position) pos: vec4f, @location(0) uv: vec2f }
@group(0) @binding(0) var<uniform> rect: Rect;
@group(0) @binding(1) var pixels: texture_2d<f32>;

@vertex fn vertex(@builtin(vertex_index) i:u32) -> Output {
  let q = vec2f(f32(i & 1u), f32(i >> 1u));
  let p = rect.dest.xy + q * rect.dest.zw;
  return Output(vec4f(p * vec2f(2,-2) + vec2f(-1,1),0,1),rect.crop.xy + q * rect.crop.zw);
}
@fragment fn fragment(inVertex:Output) -> @location(0) vec4f {
  let size = textureDimensions(pixels);
  let coord = min(vec2u(inVertex.uv * vec2f(size)),size - vec2u(1));
  return textureLoad(pixels,vec2i(coord),0);
}`;

const pipelines = new WeakMap<WebGpuSharedResources, GPURenderPipeline>();
function imagePipeline(resources: WebGpuSharedResources) {
  const cached = pipelines.get(resources);
  if (cached) return cached;
  const module = resources.device.createShaderModule({ code: CODE });
  const pipeline = resources.device.createRenderPipeline({
    layout: "auto",
    vertex: { module, entryPoint: "vertex" },
    fragment: {
      module,
      entryPoint: "fragment",
      targets: [
        {
          format: resources.format,
          blend: {
            color: { srcFactor: "src-alpha", dstFactor: "one-minus-src-alpha" },
            alpha: { srcFactor: "one", dstFactor: "one-minus-src-alpha" },
          },
        },
      ],
    },
    primitive: { topology: "triangle-strip" },
  });
  pipelines.set(resources, pipeline);
  return pipeline;
}

export class WebGpuImages {
  private images = NO_IMAGES;
  private readonly textures = new Map<InlineBitmap, GPUTexture>();
  private readonly draws: {
    image: InlineImage;
    buffer: GPUBuffer;
    group: GPUBindGroup;
  }[] = [];
  private pipeline: GPURenderPipeline | null = null;
  private grid: ImageGrid | null = null;

  update(images: readonly InlineImage[], resources: WebGpuSharedResources) {
    if (images === this.images) return false;
    this.release();
    this.images = images;
    if (!images.length) return true;
    const { device } = resources;
    this.pipeline = imagePipeline(resources);
    const layout = this.pipeline.getBindGroupLayout(0);
    for (const image of images) {
      const b = image.bitmap;
      if (Math.max(b.width, b.height) > device.limits.maxTextureDimension2D)
        continue;
      let texture = this.textures.get(b);
      if (!texture) {
        const size = { width: b.width, height: b.height };
        texture = device.createTexture({
          size,
          format: "rgba8unorm",
          usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
        });
        device.queue.writeTexture(
          { texture },
          b.rgba,
          { bytesPerRow: b.width * 4 },
          size,
        );
        this.textures.set(b, texture);
      }
      const buffer = device.createBuffer({
        size: 32,
        usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
      });
      const group = device.createBindGroup({
        layout,
        entries: [
          { binding: 0, resource: { buffer } },
          { binding: 1, resource: texture.createView() },
        ],
      });
      this.draws.push({ image, buffer, group });
    }
    return true;
  }

  draw(
    pass: GPURenderPassEncoder,
    device: GPUDevice,
    grid: ImageGrid | null,
    front: boolean,
  ) {
    if (!this.pipeline || !grid?.viewport.width || !grid.viewport.height)
      return false;
    if (grid !== this.grid) {
      for (const { image, buffer } of this.draws)
        device.queue.writeBuffer(buffer, 0, imageQuad(image, grid));
      this.grid = grid;
    }
    let drawn = false;
    for (const { image, group } of this.draws) {
      if (image.z >= 0 !== front) continue;
      if (!drawn) pass.setPipeline(this.pipeline);
      drawn = true;
      pass.setBindGroup(0, group);
      pass.draw(4);
    }
    return drawn;
  }

  release() {
    for (const texture of this.textures.values()) texture.destroy();
    for (const draw of this.draws) draw.buffer.destroy();
    this.textures.clear();
    this.draws.length = 0;
    this.images = NO_IMAGES;
    this.pipeline = null;
    this.grid = null;
  }
}
