import { attemptGc } from "./workload-instrumentation";
import { sync } from "./workload-panes";
import { type GcKind, type Run, native, number, pause } from "./workload-types";


/**
 * Raw WebGPU canvas lifecycle probe (no Tyller renderer): isolates which canvas teardown
 * strategy leaves graphics memory behind when the window is occluded and restored. The
 * "destroy" variant reproduces WebGpuCanvasPool's reclaim (unconfigure, 1x1, remove, drop).
 */
export async function canvasProbe(run: Run) {
  const { params, host } = run.context;
  const variant = params.get("variant") ?? "destroy";
  const mode = params.get("mode") ?? "orderout";
  const cycles = number(params, "cycles", 20);
  const hiddenMs = number(params, "hiddenMs", 3000);
  const visibleMs = number(params, "visibleMs", 2000);
  const resizeSteps = number(params, "resizeSteps", 8);
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error("WebGPU adapter unavailable");
  let device = await adapter.requestDevice();
  const format = navigator.gpu.getPreferredCanvasFormat();
  const width = Math.round(host.clientWidth * devicePixelRatio);
  const height = Math.round(host.clientHeight * devicePixelRatio);
  const webgl = variant.startsWith("webgl-");
  // Assigned from several closures; the casts stop control-flow narrowing to `null`.
  let canvas = null as HTMLCanvasElement | null;
  let context = null as GPUCanvasContext | null;
  let gl = null as WebGL2RenderingContext | null;
  let configured = false;
  let lastTexture = null as GPUTexture | null;
  let frame = 0;
  let timer = null as ReturnType<typeof setInterval> | null;
  const mount = () => {
    if (!canvas || !(webgl ? gl : context)) {
      canvas = document.createElement("canvas");
      canvas.style.cssText = "position:absolute;inset:0;width:100%;height:100%";
      if (webgl) {
        gl = canvas.getContext("webgl2", { alpha: false, antialias: false });
        if (!gl) throw new Error("WebGL2 context unavailable");
      } else {
        context = canvas.getContext("webgpu");
        if (!context) throw new Error("WebGPU canvas context unavailable");
      }
      configured = false;
    }
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    if (!canvas.isConnected) host.append(canvas);
    if (!webgl && context && !configured) {
      context.configure({ device, format, alphaMode: "opaque" });
      configured = true;
    }
  };
  const draw = () => {
    if (webgl) {
      if (!gl) return;
      gl.clearColor((frame++ % 255) / 255, 0.2, 0.3, 1);
      gl.clear(gl.COLOR_BUFFER_BIT);
      gl.flush();
      return;
    }
    if (!context) return;
    lastTexture = context.getCurrentTexture();
    const encoder = device.createCommandEncoder();
    encoder
      .beginRenderPass({
        colorAttachments: [
          {
            view: lastTexture.createView(),
            clearValue: { r: (frame++ % 255) / 255, g: 0.2, b: 0.3, a: 1 },
            loadOp: "clear",
            storeOp: "store",
          },
        ],
      })
      .end();
    device.queue.submit([encoder.finish()]);
  };
  const startFrames = () => {
    draw();
    timer = setInterval(draw, 33);
  };
  const stopFrames = () => {
    if (timer !== null) clearInterval(timer);
    timer = null;
  };
  const release = async () => {
    if (!canvas || !(webgl ? gl : context)) return;
    switch (variant) {
      case "destroy": // WebGpuCanvasPool.destroy: unconfigure, shrink to 1x1, remove, drop.
        context?.unconfigure();
        canvas.width = 1;
        canvas.height = 1;
        canvas.remove();
        canvas = null;
        context = null;
        configured = false;
        break;
      case "destroy-texture": // as destroy, but also destroys the last canvas texture first
        lastTexture?.destroy();
        context?.unconfigure();
        canvas.width = 1;
        canvas.height = 1;
        canvas.remove();
        canvas = null;
        context = null;
        configured = false;
        break;
      case "remove-only":
        canvas.remove();
        canvas = null;
        context = null;
        configured = false;
        break;
      case "unconfigure-only": // drop the element without shrinking it
        context?.unconfigure();
        canvas.remove();
        canvas = null;
        context = null;
        configured = false;
        break;
      case "shrink-keep": // keep element and configuration, release the large backing
        canvas.width = 1;
        canvas.height = 1;
        break;
      case "unconfigure-keep": // keep the element, drop its configuration
        context?.unconfigure();
        configured = false;
        break;
      case "hide-keep": // keep everything configured at full size, just hide
        canvas.style.visibility = "hidden";
        break;
      case "detach-keep": // WebGpuCanvasPool idle state: out of the DOM, still configured and sized
        canvas.style.visibility = "hidden";
        canvas.remove();
        break;
      case "resize-live": // nothing on release; resizes happen while visible (see resizeLive)
        break;
      case "reconfigure": {
        // Device change: keep the element, point its context at a new device, retire the old one.
        const previous = device;
        device = await adapter.requestDevice();
        configured = false;
        lastTexture = null;
        previous.destroy();
        canvas.style.visibility = "hidden";
        break;
      }
      case "webgl-destroy": // WebGlCellRenderer.dispose: remove, lose the context, shrink, drop.
        canvas.remove();
        gl?.getExtension("WEBGL_lose_context")?.loseContext();
        canvas.width = 1;
        canvas.height = 1;
        canvas = null;
        gl = null;
        break;
      case "webgl-keep":
        canvas.style.visibility = "hidden";
        break;
      default:
        throw new Error(`Unknown canvas variant ${variant}`);
    }
    lastTexture = null;
  };
  // Live backing-store resizes with frames running (a drag resize / pane relayout), ending at the
  // original size. Every step differs from its predecessor by more than the pool's slack.
  const resizeLive = async () => {
    if (variant !== "resize-live" || !canvas) return;
    const widths = [width - 160, width - 40, width - 300, width - 90, width - 220, width - 10, width - 130, width];
    const heights = [height - 100, height - 20, height - 190, height - 60, height - 140, height - 5, height - 80, height];
    for (let step = 0; step < resizeSteps && canvas; step++) {
      canvas.width = widths[step % widths.length];
      canvas.height = heights[step % heights.length];
      await pause(100);
    }
    if (canvas) {
      canvas.width = width;
      canvas.height = height;
    }
  };
  await native("show", { mode: "orderout" }); // ensure the window is key and active
  mount();
  startFrames();
  await pause(3000);
  await sync(run, "setup", { variant, mode, cycles, hiddenMs, visibleMs });
  await pause(2000);
  await sync(run, "baseline", { cycle: 0 });
  // mode "none" never touches the window: it shows the teardown leak is not specific to occlusion.
  const visibleWindow = mode === "none";
  for (let cycle = 1; cycle <= cycles; cycle++) {
    const hide = visibleWindow
      ? { ok: true, occluded: false, mode, focus: await native("show", { mode: "orderout" }) }
      : await native("hide", { mode });
    stopFrames();
    await release();
    await native("sleep", { ms: hiddenMs });
    await sync(run, `cycle-${cycle}-hidden`, { cycle, step: "hidden", hide, variant });
    const show = visibleWindow
      ? { ok: true, visible: true, key: true, active: true, mode }
      : await native("show", { mode });
    if (canvas) canvas.style.visibility = "visible";
    mount();
    startFrames();
    await resizeLive();
    await pause(visibleMs);
    await sync(run, `cycle-${cycle}-visible`, { cycle, step: "visible", show, variant });
  }
  stopFrames();
  await sync(run, "cycles-complete");
  await pause(10_000);
  await sync(run, "end+10s");
  await pause(20_000);
  await sync(run, "end+30s");
  const gcKind = (params.get("gc") ?? "none") as GcKind;
  if (gcKind !== "none") {
    const gc = await attemptGc(gcKind, 1500);
    await sync(run, "post-gc+2s", { gc });
    await pause(8000);
    await sync(run, "post-gc+10s");
  }
}
