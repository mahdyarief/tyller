import {
  createTerminalBindings,
  createTerminalPipelines,
} from "./runtimePipelines";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import type { WindowCanvasConfiguration } from "./windowCanvasTypes";

type RuntimeDeviceHooks = {
  /** Both throw when the runtime can no longer use a device. */
  readonly assertLive: () => void;
  readonly assertHealthy: () => void;
  readonly ready: () => void;
  readonly invalid: (message: string) => void;
  /** `initialized` is false when the device went away while it was being set up. */
  readonly lost: (reason: string, initialized: boolean) => void;
};

/** The GPU device with the pipelines every pane shares. */
export class RuntimeDevice {
  /** Changes with every device gained or dropped. */
  generation = 0;
  private current: GPUDevice | null = null;
  private format: GPUTextureFormat = "bgra8unorm";
  private backgroundPipeline: GPURenderPipeline | null = null;
  private glyphPipeline: GPURenderPipeline | null = null;
  private bindGroupLayout: GPUBindGroupLayout | null = null;
  private emptyStorage: GPUBuffer | null = null;

  constructor(private readonly hooks: RuntimeDeviceHooks) {}

  get device(): GPUDevice | null {
    return this.current;
  }

  resources(): WebGpuSharedResources {
    if (
      !this.current ||
      !this.backgroundPipeline ||
      !this.glyphPipeline ||
      !this.bindGroupLayout ||
      !this.emptyStorage
    ) {
      throw new Error("WebGPU terminal runtime is not ready");
    }
    return {
      device: this.current,
      format: this.format,
      backgroundPipeline: this.backgroundPipeline,
      glyphPipeline: this.glyphPipeline,
      bindGroupLayout: this.bindGroupLayout,
      emptyStorage: this.emptyStorage,
      generation: this.generation,
    };
  }

  canvasConfiguration(): WindowCanvasConfiguration {
    const { device, format, generation } = this.resources();
    return { device, format, generation };
  }

  async initialize(): Promise<void> {
    if (typeof navigator === "undefined" || !("gpu" in navigator)) {
      throw new Error("WebGPU is unavailable in this webview");
    }
    const adapter = await navigator.gpu.requestAdapter({
      powerPreference: "low-power",
    });
    this.hooks.assertLive();
    if (!adapter) throw new Error("No compatible WebGPU adapter was found");
    const device = await adapter.requestDevice({
      label: "Tyller shared terminal renderer",
    });
    try {
      this.hooks.assertLive();
      this.hooks.assertHealthy();
    } catch (error) {
      device.destroy();
      throw error;
    }
    device.addEventListener("uncapturederror", (event) => {
      if (this.current === device) this.hooks.invalid(event.error.message);
    });

    this.current = device;
    this.generation += 1;
    this.format = navigator.gpu.getPreferredCanvasFormat();
    let initialized = false;
    const generation = this.generation;
    void device.lost.then((info) => {
      if (generation === this.generation)
        this.hooks.lost(info.message || String(info.reason), initialized);
    });
    this.bindGroupLayout = createTerminalBindings(device);
    const [backgroundPipeline, glyphPipeline] = await createTerminalPipelines(
      device,
      this.format,
      this.bindGroupLayout,
    );
    this.hooks.assertLive();
    this.hooks.assertHealthy();
    this.backgroundPipeline = backgroundPipeline;
    this.glyphPipeline = glyphPipeline;
    this.emptyStorage = device.createBuffer({
      label: "Tyller terminal empty storage",
      size: 16,
      usage: GPUBufferUsage.STORAGE,
    });
    initialized = true;
    this.hooks.ready();
  }

  release(): void {
    this.generation += 1;
    this.current?.destroy();
    this.current = null;
    this.backgroundPipeline = null;
    this.glyphPipeline = null;
    this.bindGroupLayout = null;
    this.emptyStorage = null;
  }
}
