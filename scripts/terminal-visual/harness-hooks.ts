export type ReadbackState = {
  device: GPUDevice | null;
  texture: GPUTexture | null;
  pending: Array<(texture: GPUTexture) => void>;
};
export const readback: ReadbackState = { device: null, texture: null, pending: [] };

// The WebGL renderer clears its drawing buffer after presenting; keeping it lets
// the harness read the last frame back with readPixels.
let webglContext: WebGL2RenderingContext | null = null;

export function installHarnessHooks(params: URLSearchParams): void {
  let fakeRatio = Number(params.get("dpr"));
  if (fakeRatio > 0) {
    Object.defineProperty(window, "devicePixelRatio", {
      get: () => fakeRatio,
      configurable: true,
    });
    // The engine's device-pixel boxes belong to the real ratio, not the faked one: observe the
    // content box only, so every size derives from the faked ratio.
    const observe = ResizeObserver.prototype.observe;
    ResizeObserver.prototype.observe = function (target, options) {
      return observe.call(this, target, options?.box === "device-pixel-content-box" ? undefined : options);
    };
  }
  // Lets a test change the ratio live, as dragging between displays would.
  (window as unknown as { __setDpr: (value: number) => void }).__setDpr = (value) => {
    fakeRatio = value;
    window.dispatchEvent(new Event("resize"));
  };

  // A pane that is not on screen never fires requestAnimationFrame, which stalls
  // the renderer. Timers keep it running so captures work headlessly.
  if (params.get("raf") !== "native") {
    window.requestAnimationFrame = (callback) =>
      window.setTimeout(() => callback(performance.now()), 16);
    window.cancelAnimationFrame = (handle) => window.clearTimeout(handle);
  }

  function installReadbackHooks(): void {
    const requestDevice = GPUAdapter.prototype.requestDevice;
    const textureLimit = Number(params.get("maxtex"));
    GPUAdapter.prototype.requestDevice = async function (descriptor) {
      const device = await requestDevice.call(this, descriptor);
      readback.device = device;
      if (textureLimit > 0) {
        // Lets the atlas hit its capacity at a small size, to exercise eviction.
        Object.defineProperty(device, "limits", {
          value: { maxTextureDimension2D: textureLimit },
        });
      }
      return device;
    };
    const proto = GPUCanvasContext.prototype;
    const configure = proto.configure;
    proto.configure = function (config) {
      return configure.call(this, {
        ...config,
        usage: (config.usage ?? GPUTextureUsage.RENDER_ATTACHMENT) | GPUTextureUsage.COPY_SRC,
      });
    };
    const getCurrentTexture = proto.getCurrentTexture;
    proto.getCurrentTexture = function () {
      const texture = getCurrentTexture.call(this);
      readback.texture = texture;
      return texture;
    };
    const submit = GPUQueue.prototype.submit;
    GPUQueue.prototype.submit = function (buffers) {
      submit.call(this, buffers);
      const waiting = readback.pending.splice(0);
      if (waiting.length > 0 && readback.texture) {
        for (const resolve of waiting) resolve(readback.texture);
      }
    };
  }
  if ("gpu" in navigator) installReadbackHooks();

  const getContext = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function (
    this: HTMLCanvasElement,
    kind: string,
    options?: unknown,
  ) {
    const context = getContext.call(
      this,
      kind as "webgl2",
      kind === "webgl2"
        ? { ...(options as object), preserveDrawingBuffer: true }
        : (options as WebGLContextAttributes),
    );
    if (kind === "webgl2") webglContext = context as WebGL2RenderingContext;
    return context;
  } as typeof getContext;
}

export type Capture = { width: number; height: number; rgba: Uint8Array };

// Reads the pane's part of the window canvas in the most recent frame.
export async function captureFrame(options: {
  surfaceKind: string;
  surface: { setTheme(theme: never): void; diagnostics(): unknown };
  theme: unknown;
  metrics: { deviceCellWidth: number; deviceCellHeight: number };
}): Promise<Capture> {
  const { surfaceKind, surface, theme, metrics } = options;
  if (surfaceKind === "webgl") return captureWebGl();
  const wait = new Promise<GPUTexture>((resolve) => {
    readback.pending.push(resolve);
  });
  surface.setTheme(theme as never);
  const texture = await wait;
  const device = readback.device as GPUDevice;
  const bytesPerRow = Math.ceil((texture.width * 4) / 256) * 256;
  const buffer = device.createBuffer({
    size: bytesPerRow * texture.height,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
  });
  const commands = device.createCommandEncoder();
  commands.copyTextureToBuffer({ texture }, { buffer, bytesPerRow }, [texture.width, texture.height]);
  device.queue.submit([commands.finish()]);
  await buffer.mapAsync(GPUMapMode.READ);
  const source = new Uint8Array(buffer.getMappedRange());
  // The canvas is shared by every pane of the window: keep the pane's grid area only, which is
  // what its own canvas held before the window canvas existed.
  const stats = surface.diagnostics() as unknown as {
    viewport: { x: number; y: number } | null;
    cols: number;
    rows: number;
  };
  const x0 = stats.viewport?.x ?? 0;
  const y0 = stats.viewport?.y ?? 0;
  const width = Math.min(texture.width - x0, stats.cols * metrics.deviceCellWidth);
  const height = Math.min(texture.height - y0, stats.rows * metrics.deviceCellHeight);
  const rgba = new Uint8Array(width * height * 4);
  const bgra = texture.format.startsWith("bgra");
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const from = (y0 + y) * bytesPerRow + (x0 + x) * 4;
      const to = (y * width + x) * 4;
      rgba[to] = source[from + (bgra ? 2 : 0)];
      rgba[to + 1] = source[from + 1];
      rgba[to + 2] = source[from + (bgra ? 0 : 2)];
      rgba[to + 3] = 255;
    }
  }
  buffer.unmap();
  buffer.destroy();
  return { width, height, rgba };
}


// Reads the WebGL renderer's last frame (top row first).
function captureWebGl(): Capture {
  const gl = webglContext;
  if (!gl) throw new Error("no WebGL context to read back");
  const width = gl.drawingBufferWidth;
  const height = gl.drawingBufferHeight;
  const flipped = new Uint8Array(width * height * 4);
  gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, flipped);
  const rgba = new Uint8Array(width * height * 4);
  for (let y = 0; y < height; y += 1) {
    rgba.set(
      flipped.subarray((height - 1 - y) * width * 4, (height - y) * width * 4),
      y * width * 4,
    );
  }
  for (let alpha = 3; alpha < rgba.length; alpha += 4) rgba[alpha] = 255;
  return { width, height, rgba };
}

export async function post(name: string, body: BodyInit): Promise<void> {
  const response = await fetch(`/__save/${name}`, { method: "POST", body });
  if (!response.ok) throw new Error(`save ${name} failed`);
}
