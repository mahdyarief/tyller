import type { WindowCanvasConfiguration } from "./windowCanvasTypes";

/** A hidden canvas for one terminal area, configured for the device. */
export function createWindowCanvas(configuration: WindowCanvasConfiguration): {
  readonly canvas: HTMLCanvasElement;
  readonly context: GPUCanvasContext;
} {
  const canvas = document.createElement("canvas");
  canvas.setAttribute("aria-hidden", "true");
  canvas.setAttribute("data-tyller-terminal-canvas", "");
  canvas.style.cssText =
    "position:absolute;left:0;top:0;display:block;pointer-events:none;visibility:hidden;";
  const context = canvas.getContext("webgpu");
  if (!context) throw new Error("WebGPU canvas context is unavailable");
  try {
    context.configure({
      device: configuration.device,
      format: configuration.format,
      alphaMode: "opaque",
    });
  } catch (error) {
    // Never presented, so nothing is retained by dropping it.
    context.unconfigure();
    canvas.width = 1;
    canvas.height = 1;
    throw error;
  }
  return { canvas, context };
}
