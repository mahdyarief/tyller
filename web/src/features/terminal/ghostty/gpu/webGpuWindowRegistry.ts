import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import {
  findTerminalArea,
  type PaneBinding,
  WebGpuWindowCanvas,
  type WindowCanvasConfiguration,
  type WindowFrameStart,
  windowFrameNeeded,
} from "./WebGpuWindowCanvas";
import type { WebGpuCanvasStats, WebGpuRuntimeSurface } from "./webGpuRuntimeTypes";

export class WebGpuWindowRegistry {
  /** One canvas per terminal area (a window has one); never destroyed while the runtime lives. */
  private readonly windows = new Map<HTMLElement, WebGpuWindowCanvas>();
  private readonly paneWindows = new Map<WebGpuRuntimeSurface, WebGpuWindowCanvas>();
  private created = 0;
  private destroyed = 0;
  private reused = 0;

  join(
    surface: WebGpuRuntimeSurface,
    host: HTMLElement,
    config: WindowCanvasConfiguration,
    schedule: (surface: WebGpuRuntimeSurface) => void,
  ): PaneBinding {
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
        const created: WebGpuWindowCanvas = new WebGpuWindowCanvas(config, {
          requestFrame: () => this.scheduleWindow(created, schedule),
        });
        this.created += 1;
        target = created;
      }
      this.windows.set(area, target);
    }
    target.reconfigure(config);
    target.mount(area);
    this.paneWindows.set(surface, target);
    return target.addPane(surface, host);
  }

  remove(
    surface: WebGpuRuntimeSurface,
    schedule: (surface: WebGpuRuntimeSurface) => void,
  ): void {
    const target = this.paneWindows.get(surface);
    if (!target) return;
    this.paneWindows.delete(surface);
    target.removePane(surface);
    // The panes left in the window must clear what the departed one drew.
    this.scheduleWindow(target, schedule);
  }

  windowFor(surface: WebGpuRuntimeSurface): WebGpuWindowCanvas | undefined {
    return this.paneWindows.get(surface);
  }

  beginFrames(
    frameAt: number,
    surfaces: ReadonlySet<WebGpuRuntimeSurface>,
    batch: Set<WebGpuRuntimeSurface>,
    movedSurfaces: Set<WebGpuRuntimeSurface>,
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
        movedSurfaces.add(surface);
      }
    }
    return starts;
  }

  encodeFrames(
    starts: Map<WebGpuWindowCanvas, WindowFrameStart>,
    changed: ReadonlySet<WebGpuWindowCanvas>,
    resources: WebGpuSharedResources,
  ): { encoder: GPUCommandEncoder | null; rendered: boolean; revealed: WebGpuRuntimeSurface[] } {
    let encoder: GPUCommandEncoder | null = null;
    let rendered = false;
    const revealed: WebGpuRuntimeSurface[] = [];
    for (const [target, start] of starts) {
      if (
        !windowFrameNeeded({
          paneChanged: changed.has(target),
          dirty: target.isDirty,
          reallocated: start.reallocated,
          moved: start.moved.length,
          drawable: target.drawableCount(),
        })
      ) continue;
      target.consumeDirty();
      encoder ??= resources.device.createCommandEncoder({ label: "Tyller terminal window frame" });
      const result = target.encode(encoder, resources);
      if (result.drawn > 0) rendered = true;
      for (const pane of result.revealed) revealed.push(pane as WebGpuRuntimeSurface);
    }
    return { encoder, rendered, revealed };
  }

  markDirty(): void {
    for (const target of this.windows.values()) target.markDirty();
  }

  reconfigure(config: WindowCanvasConfiguration): void {
    for (const target of this.windows.values()) target.reconfigure(config);
  }

  stats(): WebGpuCanvasStats {
    const windows = [...this.windows.values()].map((target) => target.diagnostics());
    let colorBytes = 0, backingStoreResizes = 0, windowFrames = 0, reconfigured = 0, active = 0;
    for (const stats of windows) {
      colorBytes += stats.colorBytes;
      backingStoreResizes += stats.reallocations;
      windowFrames += stats.frames;
      reconfigured += stats.reconfigured;
      if (stats.panes > 0) active += 1;
    }
    return {
      active, idle: windows.length - active, parked: 0, colorBytes,
      created: this.created, reused: this.reused, reconfigured,
      destroyed: this.destroyed, backingStoreResizes, windowFrames, windows,
    };
  }

  disposeAll(): void {
    for (const target of this.windows.values()) {
      target.dispose();
      this.destroyed += 1;
    }
    this.windows.clear();
    this.paneWindows.clear();
  }

  private scheduleWindow(
    target: WebGpuWindowCanvas,
    schedule: (surface: WebGpuRuntimeSurface) => void,
  ): void {
    const pane = target.firstPane() as WebGpuRuntimeSurface | undefined;
    if (pane) schedule(pane);
  }
}
