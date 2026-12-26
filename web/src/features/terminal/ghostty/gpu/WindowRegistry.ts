import {
  findTerminalArea,
  type PaneBinding,
  WebGpuWindowCanvas,
  type WindowCanvasConfiguration,
  type WindowFrameStart,
  windowFrameNeeded,
} from "./WebGpuWindowCanvas";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import type {
  WebGpuCanvasStats,
  WebGpuRuntimeSurface,
} from "./webGpuRuntimeTypes";

type WindowRegistryHooks = {
  readonly configuration: () => WindowCanvasConfiguration;
  readonly schedule: (surface: WebGpuRuntimeSurface) => void;
};

/** The window canvases and which pane is drawn in which. */
export class WindowRegistry {
  /** One canvas per terminal area (a window has one); never destroyed while the runtime lives. */
  private readonly windows = new Map<HTMLElement, WebGpuWindowCanvas>();
  private readonly paneWindows = new Map<
    WebGpuRuntimeSurface,
    WebGpuWindowCanvas
  >();
  private created = 0;
  private destroyed = 0;
  private reused = 0;

  constructor(private readonly hooks: WindowRegistryHooks) {}

  of(surface: WebGpuRuntimeSurface): WebGpuWindowCanvas | undefined {
    return this.paneWindows.get(surface);
  }

  join(surface: WebGpuRuntimeSurface, host: HTMLElement): PaneBinding {
    const area = findTerminalArea(host);
    let target = this.windows.get(area);
    if (!target) {
      // An area that is gone (a remounted stack) hands its canvas over: the element is never
      // destroyed, because WebKit would keep its swapchain.
      for (const [oldArea, candidate] of this.windows) {
        if (candidate.paneCount > 0 || oldArea.isConnected) continue;
        this.windows.delete(oldArea);
        target = candidate;
        this.reused += 1;
        break;
      }
      if (!target) {
        const created: WebGpuWindowCanvas = new WebGpuWindowCanvas(
          this.hooks.configuration(),
          { requestFrame: () => this.schedule(created) },
        );
        this.created += 1;
        target = created;
      }
      this.windows.set(area, target);
    }
    target.reconfigure(this.hooks.configuration());
    target.mount(area);
    this.paneWindows.set(surface, target);
    return target.addPane(surface, host);
  }

  private schedule(target: WebGpuWindowCanvas): void {
    const pane = target.firstPane() as WebGpuRuntimeSurface | undefined;
    if (pane) this.hooks.schedule(pane);
  }

  leave(surface: WebGpuRuntimeSurface): void {
    const target = this.paneWindows.get(surface);
    if (!target) return;
    this.paneWindows.delete(surface);
    target.removePane(surface);
    // The panes left in the window must clear what the departed one drew.
    this.schedule(target);
  }

  markDirty(): void {
    for (const target of this.windows.values()) target.markDirty();
  }

  reconfigure(): void {
    const configuration = this.hooks.configuration();
    for (const target of this.windows.values())
      target.reconfigure(configuration);
  }

  /** Starts the frame of every window in use and adds the panes that moved to `batch` and `moved`. */
  layout(
    frameAt: number,
    surfaces: ReadonlySet<WebGpuRuntimeSurface>,
    batch: Set<WebGpuRuntimeSurface>,
    moved: Set<WebGpuRuntimeSurface>,
  ): Map<WebGpuWindowCanvas, WindowFrameStart> {
    const starts = new Map<WebGpuWindowCanvas, WindowFrameStart>();
    for (const target of this.windows.values()) {
      if (target.paneCount === 0) continue;
      target.verifyGeometry(frameAt);
      const start = target.beginFrame();
      starts.set(target, start);
      for (const pane of start.moved) {
        const surface = pane as WebGpuRuntimeSurface;
        if (!surfaces.has(surface)) continue;
        batch.add(surface);
        moved.add(surface);
      }
    }
    return starts;
  }

  /** The commands that draw every window that needs it; null when nothing was drawn. */
  encode(
    starts: ReadonlyMap<WebGpuWindowCanvas, WindowFrameStart>,
    changed: ReadonlySet<WebGpuWindowCanvas>,
    resources: WebGpuSharedResources,
    /** Receives the panes drawn for the first time. */
    revealed: WebGpuRuntimeSurface[],
  ): GPUCommandEncoder | null {
    let encoder: GPUCommandEncoder | null = null;
    let rendered = false;
    for (const [target, start] of starts) {
      if (
        !windowFrameNeeded({
          paneChanged: changed.has(target),
          dirty: target.isDirty,
          reallocated: start.reallocated,
          moved: start.moved.length,
          drawable: target.drawableCount(),
        })
      )
        continue;
      target.consumeDirty();
      encoder ??= resources.device.createCommandEncoder({
        label: "Tyller terminal window frame",
      });
      const result = target.encode(encoder, resources);
      if (result.drawn > 0) rendered = true;
      for (const pane of result.revealed)
        revealed.push(pane as WebGpuRuntimeSurface);
    }
    return rendered ? encoder : null;
  }

  stats(): WebGpuCanvasStats {
    const windows = [...this.windows.values()].map((target) =>
      target.diagnostics(),
    );
    let colorBytes = 0;
    let backingStoreResizes = 0;
    let windowFrames = 0;
    let reconfigured = 0;
    let active = 0;
    for (const stats of windows) {
      colorBytes += stats.colorBytes;
      backingStoreResizes += stats.reallocations;
      windowFrames += stats.frames;
      reconfigured += stats.reconfigured;
      if (stats.panes > 0) active += 1;
    }
    return {
      active,
      idle: windows.length - active,
      parked: 0,
      colorBytes,
      created: this.created,
      reused: this.reused,
      reconfigured,
      destroyed: this.destroyed,
      backingStoreResizes,
      windowFrames,
      windows,
    };
  }

  /** Final teardown of the canvases: the runtime never presents again. */
  dispose(): void {
    for (const target of this.windows.values()) {
      target.dispose();
      this.destroyed += 1;
    }
    this.windows.clear();
    this.paneWindows.clear();
  }
}
