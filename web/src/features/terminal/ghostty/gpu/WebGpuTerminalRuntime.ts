import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import { smoothHooks } from "@/core/smoothHooks";
import { subscribeTerminalResizeInteraction } from "@/core/terminalResizeInteraction";
import { SurfaceFramePacer } from "@/features/terminal/ghostty/SurfaceFramePacer";
import { requestTerminalFrame } from "@/features/terminal/ghostty/terminalAnimationFrame";
import { subscribeWindowPresentation, terminalWindowPresentation } from "@/core/windowPresentation";
import type { WindowPresentation } from "@/core/WindowPresentationPolicy";
import { bindTerminalWindowFocus, terminalFrameIntervalMs, terminalWindowFocused } from "../../../../core/renderScheduling";
import { GcPressureMirror, gcPressureOptionsFromStorage } from "./GcPressure";
import type { TerminalFontMetrics } from "./terminalVisuals";
import type { PaneBinding, WebGpuWindowCanvas, WindowCanvasConfiguration } from "./WebGpuWindowCanvas";
import { WebGpuAtlasPool } from "./webGpuAtlasPool";
import { createSharedGpuResources } from "./webGpuSharedPipeline";
import { WebGpuWindowRegistry } from "./webGpuWindowRegistry";
import {
  FIRST_FRAME_RASTER_BUDGET_MS, GPU_COMPLETION_TIMEOUT_MS, MAX_IN_FLIGHT_FRAMES,
  RASTER_BUDGET_MS, LatencyTracker, createRasterBudget, toError,
  type GlyphAtlasLease, type WebGpuCanvasStats, type WebGpuRuntimeStats, type WebGpuRuntimeSurface,
} from "./webGpuRuntimeTypes";

export {
  FIRST_FRAME_RASTER_BUDGET_MS, GPU_COMPLETION_TIMEOUT_MS, RASTER_BUDGET_MS, createRasterBudget,
};
export type { GlyphAtlasLease, WebGpuCanvasStats, WebGpuRuntimeStats, WebGpuRuntimeSurface };

export class WebGpuTerminalRuntime {
  private readonly windows = new WebGpuWindowRegistry();
  private readonly gcMirror = new GcPressureMirror(gcPressureOptionsFromStorage());
  private readonly surfaces = new Set<WebGpuRuntimeSurface>();
  private dirtySurfaces = new Set<WebGpuRuntimeSurface>();
  private renderSurfaces = new Set<WebGpuRuntimeSurface>();
  private readonly movedSurfaces = new Set<WebGpuRuntimeSurface>();
  private readonly atlasPool: WebGpuAtlasPool;
  private device: GPUDevice | null = null;
  private format: GPUTextureFormat = "bgra8unorm";
  private backgroundPipeline: GPURenderPipeline | null = null;
  private glyphPipeline: GPURenderPipeline | null = null;
  private bindGroupLayout: GPUBindGroupLayout | null = null;
  private emptyStorage: GPUBuffer | null = null;
  private cancelAnimation: (() => void) | null = null;
  private frameTimer: ReturnType<typeof setTimeout> | null = null;
  private frameTimerDueAt = 0;
  private recovering: Promise<void> | null = null;
  private pendingRecoveryReason: string | null = null;
  private generation = 0;
  private submittedFrames = 0;
  private confirmedFrames = 0;
  private completionTimer: ReturnType<typeof setTimeout> | null = null;
  private readonly pendingReveals = new Map<WebGpuRuntimeSurface, number>();
  private peakInFlightFrames = 0;
  private animationFrames = 0;
  private idleAnimationFrames = 0;
  private timerWakeups = 0;
  private workDoneWaits = 0;
  private stalledFrameRequests = 0;
  private readonly workDoneLatency = new LatencyTracker();
  private readonly focusedLatency = new LatencyTracker();
  private readonly backgroundLatency = new LatencyTracker();
  private latestWait: { through: number; completion: Promise<unknown> } | null = null;
  private deviceRecoveries = 0;
  private fatalError: Error | null = null;
  private windowFocused = terminalWindowFocused();
  private readonly pacer = new SurfaceFramePacer();
  private unbindWindowFocus: () => void = () => {};
  private unbindPresentation: () => void = () => {};
  private unbindResizeInteraction: () => void = () => {};
  private disposed = false;

  private constructor() {
    this.atlasPool = new WebGpuAtlasPool(
      () => this.disposed,
      () => this.resources().device,
      (surface) => this.surfaces.has(surface),
      (surface) => this.schedule(surface),
      (surface) => this.movedSurfaces.add(surface),
    );
  }

  static async create(): Promise<WebGpuTerminalRuntime> {
    const runtime = new WebGpuTerminalRuntime();
    try {
      await runtime.initializeDevice();
      runtime.unbindPresentation = subscribeWindowPresentation(runtime.handleVisibility);
      runtime.unbindWindowFocus = bindTerminalWindowFocus(runtime.handleWindowFocus);
      runtime.unbindResizeInteraction = subscribeTerminalResizeInteraction(runtime.handleResizeInteraction);
      return runtime;
    } catch (error) {
      runtime.dispose();
      throw error;
    }
  }

  register(surface: WebGpuRuntimeSurface, host?: HTMLElement): PaneBinding | null {
    this.assertLive();
    this.assertHealthy();
    const binding = host ? this.windows.join(surface, host, this.canvasConfiguration(), (s) => this.schedule(s)) : null;
    this.surfaces.add(surface);
    this.updateCompletionTimer();
    surface.handleWindowFocus?.(this.windowFocused);
    const state = terminalWindowPresentation();
    surface.handleVisibilityChange(state.visible && !this.pendingRecoveryReason && !this.recovering);
    return binding;
  }

  unregister(surface: WebGpuRuntimeSurface): void {
    this.surfaces.delete(surface);
    this.updateCompletionTimer();
    this.pendingReveals.delete(surface);
    this.dirtySurfaces.delete(surface);
    this.renderSurfaces.delete(surface);
    this.windows.remove(surface, (s) => this.schedule(s));
    if (this.dirtySurfaces.size === 0) this.cancelScheduledFrame();
  }

  private canvasConfiguration(): WindowCanvasConfiguration {
    const resources = this.resources();
    return { device: resources.device, format: resources.format, generation: resources.generation };
  }

  private readonly handleResizeInteraction = (active: boolean): void => {
    this.pacer.setGesture(active);
    if (!this.disposed) this.requestFrame();
  };

  interact(surface: WebGpuRuntimeSurface): void {
    if (this.disposed || !this.surfaces.has(surface)) return;
    this.pacer.interact(surface, performance.now());
    this.requestFrame();
  }

  schedule(surface: WebGpuRuntimeSurface): void {
    if (this.disposed || this.fatalError || !this.surfaces.has(surface)) return;
    this.dirtySurfaces.add(surface);
    this.pacer.dirty(surface, performance.now());
    this.requestFrame();
  }

  acquireGlyphAtlas(metrics: TerminalFontMetrics, user?: WebGpuRuntimeSurface): GlyphAtlasLease {
    this.assertLive();
    return this.atlasPool.acquire(metrics, user);
  }

  resources(): WebGpuSharedResources {
    this.assertLive();
    if (!this.device || !this.backgroundPipeline || !this.glyphPipeline || !this.bindGroupLayout || !this.emptyStorage) {
      throw new Error("WebGPU terminal runtime is not ready");
    }
    return {
      device: this.device, format: this.format, backgroundPipeline: this.backgroundPipeline,
      glyphPipeline: this.glyphPipeline, bindGroupLayout: this.bindGroupLayout,
      emptyStorage: this.emptyStorage, generation: this.generation,
    };
  }

  diagnostics(): WebGpuRuntimeStats {
    return {
      canvases: this.windows.stats(),
      gcMirror: this.gcMirror.diagnostics(),
      generation: this.generation,
      surfaceCount: this.surfaces.size,
      ...this.atlasPool.collectStats(),
      submittedFrames: this.submittedFrames,
      inFlightFrames: this.inFlightFrames,
      peakInFlightFrames: this.peakInFlightFrames,
      animationFrames: this.animationFrames,
      idleAnimationFrames: this.idleAnimationFrames,
      timerWakeups: this.timerWakeups,
      workDoneWaits: this.workDoneWaits,
      workDoneLatency: this.workDoneLatency.snapshot(),
      stalledFrameRequests: this.stalledFrameRequests,
      frameLatency: { focused: this.focusedLatency.snapshot(), background: this.backgroundLatency.snapshot() },
      deviceRecoveries: this.deviceRecoveries,
      recoveryPending: this.recovering !== null || this.pendingRecoveryReason !== null,
      pendingSurfaces: this.dirtySurfaces.size,
      windowFocused: this.windowFocused,
      targetFrameIntervalMs: terminalFrameIntervalMs(this.windowFocused, this.hasFocusedSurface()),
      frameScheduled: this.cancelAnimation !== null || this.frameTimer !== null,
      healthy: this.fatalError === null,
      lastError: this.fatalError?.message ?? null,
    };
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.unbindPresentation();
    this.unbindWindowFocus();
    this.unbindResizeInteraction();
    this.cancelScheduledFrame();
    this.dirtySurfaces.clear();
    this.renderSurfaces.clear();
    this.surfaces.clear();
    this.atlasPool.disposeAll();
    this.windows.disposeAll();
    this.releaseDevice();
  }

  private readonly handleVisibility = ({ visible }: WindowPresentation): void => {
    if (visible && (this.pendingRecoveryReason || this.recovering)) {
      if (this.pendingRecoveryReason) void this.recoverDevice(this.pendingRecoveryReason);
      return;
    }
    if (!visible) this.cancelScheduledFrame();
    this.updateCompletionTimer();
    for (const surface of this.surfaces) surface.handleVisibilityChange(visible);
    if (visible) {
      this.pacer.reset();
      this.windows.markDirty();
      this.requestFrame();
    }
  };

  private readonly handleWindowFocus = (focused: boolean): void => {
    if (this.windowFocused === focused) return;
    this.windowFocused = focused;
    for (const surface of this.surfaces) surface.handleWindowFocus?.(focused);
    this.cancelScheduledFrame();
    this.requestFrame();
  };

  private canDraw(): boolean {
    return (
      this.dirtySurfaces.size > 0 && !this.disposed && !this.fatalError &&
      !this.recovering && !this.pendingRecoveryReason &&
      this.inFlightFrames < MAX_IN_FLIGHT_FRAMES && terminalWindowPresentation().visible
    );
  }

  private requestFrame(): void {
    if (this.inFlightFrames >= MAX_IN_FLIGHT_FRAMES && this.dirtySurfaces.size > 0) this.stalledFrameRequests += 1;
    if (this.cancelAnimation !== null || !this.canDraw()) return;
    const now = performance.now();
    const plan = this.pacer.plan(this.dirtySurfaces, this.windowFocused, now);
    if (plan.kind === "idle") return;
    if (this.frameTimer !== null) {
      if (plan.kind === "wait" && now + plan.delayMs >= this.frameTimerDueAt - 0.5) return;
      this.cancelScheduledFrame();
    }
    if (plan.kind === "wait") {
      this.frameTimerDueAt = now + plan.delayMs;
      this.frameTimer = setTimeout(() => { this.frameTimer = null; this.timerWakeups += 1; this.requestFrame(); }, plan.delayMs);
      return;
    }
    this.cancelAnimation = requestTerminalFrame((frameAt) => this.flushFrame(frameAt));
  }

  private flushFrame(frameAt = performance.now()): void {
    const benchStart = __TYLLER_BENCH__ ? performance.now() : 0;
    this.cancelAnimation = null;
    this.pacer.frameStarted(frameAt);
    this.animationFrames += 1;
    if (!this.canDraw()) return;
    const batch = this.dirtySurfaces;
    this.dirtySurfaces = this.renderSurfaces;
    this.renderSurfaces = batch;
    try {
      const resources = this.resources();
      const starts = this.windows.beginFrames(frameAt, this.surfaces, batch, this.movedSurfaces);
      const changed = new Set<WebGpuWindowCanvas>();
      let due = 0;
      this.atlasPool.applyFlushes(batch);
      const budget = createRasterBudget(RASTER_BUDGET_MS);
      for (const surface of batch) {
        if (!this.surfaces.has(surface)) continue;
        if (!this.movedSurfaces.has(surface) && !this.pacer.due(surface, this.windowFocused, frameAt)) {
          this.dirtySurfaces.add(surface);
          continue;
        }
        due += 1;
        const waited = this.pacer.waited(surface, frameAt);
        if (waited !== undefined) (surface.isFocused() ? this.focusedLatency : this.backgroundLatency).record(waited);
        this.pacer.settled(surface);
        try {
          if (surface.prepareFrame(resources, budget)) {
            this.pacer.presented(surface, frameAt);
            const target = this.windows.windowFor(surface);
            if (target) changed.add(target);
          }
        } catch (error) {
          surface.handleRuntimeError(toError(error));
        }
      }
      this.movedSurfaces.clear();
      this.atlasPool.rebindUsers(resources);
      if (due === 0) this.idleAnimationFrames += 1;
      const { encoder, rendered, revealed } = this.windows.encodeFrames(starts, changed, resources);
      let submitted = false;
      if (encoder && rendered) {
        resources.device.queue.submit([encoder.finish()]);
        this.submittedFrames += 1;
        if (__TYLLER_BENCH__) { const now = performance.now(); smoothHooks()?.frame(now, now - benchStart); }
        submitted = true;
        this.gcMirror.noteFrame();
        this.peakInFlightFrames = Math.max(this.peakInFlightFrames, this.inFlightFrames);
        for (const pane of revealed) this.pendingReveals.set(pane, this.submittedFrames);
        if (!this.latestWait || revealed.length > 0) this.confirmFrames();
        this.updateCompletionTimer();
      }
      this.atlasPool.releaseRetired(submitted, () => this.confirmFrames());
    } catch (error) {
      this.disable(toError(error));
    }
    batch.clear();
    this.atlasPool.flushDeferredReap();
    this.requestFrame();
  }

  private get inFlightFrames(): number { return this.submittedFrames - this.confirmedFrames; }

  private updateCompletionTimer(progress = false): void {
    const waiting = this.inFlightFrames > 0 && this.surfaces.size > 0 && terminalWindowPresentation().visible;
    if (this.completionTimer !== null && (progress || !waiting)) { clearTimeout(this.completionTimer); this.completionTimer = null; }
    if (waiting && this.completionTimer === null) {
      this.completionTimer = setTimeout(() => {
        this.completionTimer = null;
        if (terminalWindowPresentation().visible) this.disable(new Error("WebGPU frame completion timed out"));
      }, GPU_COMPLETION_TIMEOUT_MS);
    }
  }

  private confirmFrames(): Promise<unknown> {
    const through = this.submittedFrames;
    if (this.latestWait?.through === through) return this.latestWait.completion;
    const completion = this.device?.queue.onSubmittedWorkDone();
    if (!completion) return Promise.resolve();
    this.workDoneWaits += 1;
    this.latestWait = { through, completion };
    const issuedAt = performance.now();
    void completion.then(
      () => {
        if (through <= this.confirmedFrames) return;
        this.workDoneLatency.record(performance.now() - issuedAt);
        this.confirmedFrames = through;
        if (this.latestWait?.through === through) this.latestWait = null;
        this.updateCompletionTimer(true);
        if (this.inFlightFrames > 0 && !this.latestWait) this.confirmFrames();
        this.requestFrame();
        if (this.pendingReveals.size === 0) return;
        for (const [pane, firstFrame] of this.pendingReveals) {
          if (firstFrame > through) continue;
          this.pendingReveals.delete(pane);
          pane.handleCanvasRevealed?.();
        }
      },
      (error: unknown) => {
        if (through <= this.confirmedFrames) return;
        void this.recoverDevice(toError(error).message);
      },
    );
    return completion;
  }

  private hasFocusedSurface(): boolean {
    for (const surface of this.surfaces) if (surface.isFocused()) return true;
    return false;
  }

  private cancelScheduledFrame(): void {
    this.cancelAnimation?.();
    this.cancelAnimation = null;
    if (this.frameTimer !== null) clearTimeout(this.frameTimer);
    this.frameTimer = null;
  }

  private async initializeDevice(): Promise<void> {
    if (typeof navigator === "undefined" || !("gpu" in navigator)) throw new Error("WebGPU is unavailable in this webview");
    const adapter = await navigator.gpu.requestAdapter({ powerPreference: "low-power" });
    this.assertLive();
    if (!adapter) throw new Error("No compatible WebGPU adapter was found");
    const device = await adapter.requestDevice({ label: "Tyller shared terminal renderer" });
    if (this.disposed || this.fatalError) { device.destroy(); this.assertLive(); this.assertHealthy(); }
    device.addEventListener("uncapturederror", (event) => {
      if (this.disposed || this.device !== device) return;
      this.disable(new Error(`WebGPU validation error: ${event.error.message}`));
    });
    this.device = device;
    this.generation += 1;
    this.format = navigator.gpu.getPreferredCanvasFormat();
    let initialized = false;
    const generation = this.generation;
    void device.lost.then((info) => {
      if (!this.disposed && !this.fatalError && generation === this.generation) {
        const reason = info.message || String(info.reason);
        if (!initialized || this.recovering) this.disable(new Error(`WebGPU device was lost during initialization: ${reason}`));
        else void this.recoverDevice(reason);
      }
    });
    const shared = await createSharedGpuResources(device, this.format);
    this.assertLive();
    this.assertHealthy();
    this.bindGroupLayout = shared.bindGroupLayout;
    this.backgroundPipeline = shared.backgroundPipeline;
    this.glyphPipeline = shared.glyphPipeline;
    this.emptyStorage = shared.emptyStorage;
    initialized = true;
    this.windows.reconfigure(this.canvasConfiguration());
  }

  private recoverDevice(reason: string): Promise<void> {
    if (this.disposed || this.fatalError) return Promise.resolve();
    if (this.recovering) return this.recovering;
    this.cancelScheduledFrame();
    if (!this.pendingRecoveryReason) {
      this.pendingRecoveryReason = reason;
      for (const surface of this.surfaces) surface.handleDeviceLoss();
      this.atlasPool.suspendAll();
      this.releaseDevice();
    }
    if (!terminalWindowPresentation().visible) return Promise.resolve();
    this.pendingRecoveryReason = null;
    this.recovering = (async () => {
      try {
        await this.initializeDevice();
        this.deviceRecoveries += 1;
        const state = terminalWindowPresentation();
        for (const surface of this.surfaces) {
          surface.handleVisibilityChange(state.visible);
          this.dirtySurfaces.add(surface);
        }
      } catch (error) {
        if (!this.disposed) this.disable(new Error(`WebGPU recovery failed after ${reason}: ${toError(error).message}`));
      } finally {
        this.recovering = null;
        this.requestFrame();
      }
    })();
    return this.recovering;
  }

  private disable(error: Error): void {
    if (this.disposed || this.fatalError) return;
    this.fatalError = error;
    this.cancelScheduledFrame();
    this.dirtySurfaces.clear();
    this.renderSurfaces.clear();
    for (const surface of [...this.surfaces]) surface.handleRuntimeError(error);
    this.atlasPool.disposeAll();
    this.windows.disposeAll();
    this.releaseDevice();
  }

  private releaseDevice(): void {
    this.generation += 1;
    this.pendingReveals.clear();
    this.latestWait = null;
    this.confirmedFrames = this.submittedFrames;
    this.updateCompletionTimer();
    this.device?.destroy();
    this.device = null;
    this.backgroundPipeline = null;
    this.glyphPipeline = null;
    this.bindGroupLayout = null;
    this.emptyStorage = null;
  }

  private assertHealthy(): void {
    if (this.fatalError) throw new Error(`WebGPU terminal runtime is disabled: ${this.fatalError.message}`);
  }
  private assertLive(): void {
    if (this.disposed) throw new Error("WebGPU terminal runtime is disposed");
  }
}

let sharedRuntime: WebGpuTerminalRuntime | null = null;
let sharedRuntimePromise: Promise<WebGpuTerminalRuntime> | null = null;

export function getWebGpuTerminalRuntime(): Promise<WebGpuTerminalRuntime> {
  sharedRuntimePromise ??= WebGpuTerminalRuntime.create()
    .then((runtime) => { sharedRuntime = runtime; return runtime; })
    .catch((error) => { sharedRuntime = null; sharedRuntimePromise = null; throw error; });
  return sharedRuntimePromise;
}

export function webGpuTerminalRuntimeDiagnostics(): WebGpuRuntimeStats | null {
  return sharedRuntime?.diagnostics() ?? null;
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    void sharedRuntimePromise?.then((runtime) => runtime.dispose()).catch(() => undefined);
    sharedRuntime = null;
    sharedRuntimePromise = null;
  });
}
