import { BACKGROUND_SHADER, GLYPH_SHADER } from "./shaders";

export interface SharedGpuPipelineResources {
  readonly bindGroupLayout: GPUBindGroupLayout;
  readonly backgroundPipeline: GPURenderPipeline;
  readonly glyphPipeline: GPURenderPipeline;
  readonly emptyStorage: GPUBuffer;
}

export async function createSharedGpuResources(
  device: GPUDevice,
  format: GPUTextureFormat,
): Promise<SharedGpuPipelineResources> {
  const visibility = GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT;
  const storage = (binding: number): GPUBindGroupLayoutEntry => ({
    binding,
    visibility,
    buffer: { type: "read-only-storage" },
  });
  const atlasTexture = (binding: number): GPUBindGroupLayoutEntry => ({
    binding,
    visibility: GPUShaderStage.FRAGMENT,
    texture: { sampleType: "unfilterable-float" },
  });
  const bindGroupLayout = device.createBindGroupLayout({
    label: "Tyller terminal bindings",
    entries: [
      { binding: 0, visibility, buffer: { type: "uniform" } },
      storage(1),
      storage(2),
      storage(3),
      storage(4),
      atlasTexture(5),
      atlasTexture(6),
    ],
  });
  const layout = device.createPipelineLayout({ bindGroupLayouts: [bindGroupLayout] });
  const backgroundModule = device.createShaderModule({ label: "Tyller terminal background shader", code: BACKGROUND_SHADER });
  const glyphModule = device.createShaderModule({ label: "Tyller terminal glyph shader", code: GLYPH_SHADER });
  const [backgroundPipeline, glyphPipeline] = await Promise.all([
    device.createRenderPipelineAsync({
      label: "Tyller terminal background pipeline",
      layout,
      vertex: { module: backgroundModule, entryPoint: "vertex_main" },
      fragment: { module: backgroundModule, entryPoint: "fragment_main", targets: [{ format }] },
      primitive: { topology: "triangle-list" },
    }),
    device.createRenderPipelineAsync({
      label: "Tyller terminal glyph pipeline",
      layout,
      vertex: { module: glyphModule, entryPoint: "vertex_main" },
      fragment: {
        module: glyphModule,
        entryPoint: "fragment_main",
        targets: [{
          format,
          blend: {
            color: { srcFactor: "src-alpha", dstFactor: "one-minus-src-alpha" },
            alpha: { srcFactor: "one", dstFactor: "one-minus-src-alpha" },
          },
        }],
      },
      primitive: { topology: "triangle-list" },
    }),
  ]);
  const emptyStorage = device.createBuffer({ label: "Tyller terminal empty storage", size: 16, usage: GPUBufferUsage.STORAGE });
  return { bindGroupLayout, backgroundPipeline, glyphPipeline, emptyStorage };
}
