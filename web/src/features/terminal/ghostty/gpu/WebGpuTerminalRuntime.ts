import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import { smoothHooks } from "@/core/smoothHooks";
import { subscribeTerminalResizeInteraction } from "@/core/terminalResizeInteraction";
import { SurfaceFramePacer } from "@/features/terminal/ghostty/SurfaceFramePacer";
import {
  subscribeWindowPresentation,
  terminalWindowPresentation,
} from "@/core/windowPresentation";
import type { WindowPresentation } from "@/core/WindowPresentationPolicy";
import {
  bindTerminalWindowFocus,
  terminalFrameIntervalMs,
  terminalWindowFocused,
} from "../../../../core/renderScheduling";
import { AtlasPool } from "./AtlasPool";
import { FrameClock } from "./FrameClock";
import { FrameCompletion } from "./FrameCompletion";
import {
  GcPressureMirror,
  gcPressureOptionsFromStorage,
} from "./GcPressureMirror";
import { RuntimeDevice } from "./RuntimeDevice";
import type { TerminalFontMetrics } from "./terminalVisuals";
import type { PaneBinding, WebGpuWindowCanvas } from "./WebGpuWindowCanvas";
import { WindowRegistry } from "./WindowRegistry";
import {
  type GlyphAtlasLease,
  LatencyTracker,
  MAX_IN_FLIGHT_FRAMES,
  RASTER_BUDGET_MS,
  type WebGpuRuntimeStats,
  type WebGpuRuntimeSurface,
  createRasterBudget,
  toError,
} from "./webGpuRuntimeTypes";

export {
  GPU_COMPLETION_TIMEOUT_MS,
  RASTER_BUDGET_MS,
  FIRST_FRAME_RASTER_BUDGET_MS,
  type WebGpuRuntimeSurface,
  type GlyphAtlasLease,
  type WebGpuCanvasStats,
  type WebGpuRuntimeStats,
  createRasterBudget,
} from "./webGpuRuntimeTypes";

export class WebGpuTerminalRuntime {
  private readonly surfaces = new Set<WebGpuRuntimeSurface>();
  private readonly windows = new WindowRegistry({
    configuration: () => this.gpu.canvasConfiguration(),
    schedule: (surface) => this.schedule(surface),
  });
  private readonly gcMirror = new GcPressureMirror(
    gcPressureOptionsFromStorage(),
  );
  private dirtySurfaces = new Set<WebGpuRuntimeSurface>();
  private renderSurfaces = new Set<WebGpuRuntimeSurface>();
  /**
   * Panes that must prepare in this frame whatever their pace: their rectangle changed, or an
   * atlas flush invalidated the glyph indices their uploaded cells name.
   */
  private readonly movedSurfaces = new Set<WebGpuRuntimeSurface>();
  private readonly atlases = new AtlasPool(this.surfaces, {
    device: () => this.resources().device,
    schedule: (surface) => this.schedule(surface),
  });
  private readonly frames = new FrameCompletion(this.surfaces, {
    device: () => this.gpu.device,
    advanced: () => this.requestFrame(),
    failed: (error) => void this.recoverDevice(error.message),
    timedOut: () =>
      this.disable(new Error("WebGPU frame completion timed out")),
  });
  private readonly gpu = new RuntimeDevice({
    assertLive: () => this.assertLive(),
    assertHealthy: () => this.assertHealthy(),
    ready: () => this.windows.reconfigure(),
    invalid: (message) => {
      this.disable(new Error(`WebGPU validation error: ${message}`));
    },
    lost: (reason, initialized) => {
      if (this.disposed || this.fatalError) return;
      if (!initialized || this.recovering) {
        this.disable(
          new Error(`WebGPU device was lost during initialization: ${reason}`),
        );
      } else void this.recoverDevice(reason);
    },
  });
  private readonly clock = new FrameClock({
    wake: () => this.requestFrame(),
    frame: (frameAt) => this.flushFrame(frameAt),
  });
  private recovering: Promise<void> | null = null;
  private pendingRecoveryReason: string | null = null;
  private animationFrames = 0;
  private idleAnimationFrames = 0;
  private stalledFrameRequests = 0;
  private readonly focusedLatency = new LatencyTracker();
  private readonly backgroundLatency = new LatencyTracker();
  private deviceRecoveries = 0;
  private fatalError: Error | null = null;
  private windowFocused = terminalWindowFocused();
  private readonly pacer = new SurfaceFramePacer();
  private unbindWindowFocus: () => void = () => {};
  private unbindPresentation: () => void = () => {};
  private unbindResizeInteraction: () => void = () => {};
  private disposed = false;

  private constructor() {}

  static async create(): Promise<WebGpuTerminalRuntime> {
    const runtime = new WebGpuTerminalRuntime();
    try {
      await runtime.gpu.initialize();
      runtime.unbindPresentation = subscribeWindowPresentation(
        runtime.handleVisibility,
      );
      runtime.unbindWindowFocus = bindTerminalWindowFocus(
        runtime.handleWindowFocus,
      );
      runtime.unbindResizeInteraction = subscribeTerminalResizeInteraction(
        runtime.handleResizeInteraction,
      );
      return runtime;
    } catch (error) {
      runtime.dispose();
      throw error;
    }
  }

  /**
   * Registers a surface for frames. With a `host` the surface also joins the window canvas of
   * the terminal area the host lives in and gets the binding through which it reports its
   * layout and reads its rectangle.
   */
  register(
    surface: WebGpuRuntimeSurface,
    host?: HTMLElement,
  ): PaneBinding | null {
    this.assertLive();
    this.assertHealthy();
    const binding = host ? this.windows.join(surface, host) : null;
    this.surfaces.add(surface);
    this.frames.updateTimer();
    surface.handleWindowFocus?.(this.windowFocused);
    const state = terminalWindowPresentation();
    surface.handleVisibilityChange(
      state.visible && !this.pendingRecoveryReason && !this.recovering,
    );
    return binding;
  }

  unregister(surface: WebGpuRuntimeSurface): void {
    this.surfaces.delete(surface);
    this.frames.forget(surface);
    this.dirtySurfaces.delete(surface);
    this.renderSurfaces.delete(surface);
    this.windows.leave(surface);
    if (this.dirtySurfaces.size === 0) this.clock.cancel();
  }

  /** While a resize gesture is live every pane follows the layout at display rate. */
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

  acquireGlyphAtlas(
    metrics: TerminalFontMetrics,
    user?: WebGpuRuntimeSurface,
  ): GlyphAtlasLease {
    this.assertLive();
    return this.atlases.acquire(metrics, user);
  }

  resources(): WebGpuSharedResources {
    this.assertLive();
    return this.gpu.resources();
  }

  diagnostics(): WebGpuRuntimeStats {
    return {
      canvases: this.windows.stats(),
      gcMirror: this.gcMirror.diagnostics(),
      generation: this.gpu.generation,
      surfaceCount: this.surfaces.size,
      ...this.atlases.stats(),
      submittedFrames: this.frames.submitted,
      inFlightFrames: this.frames.inFlight,
      peakInFlightFrames: this.frames.peakInFlight,
      animationFrames: this.animationFrames,
      idleAnimationFrames: this.idleAnimationFrames,
      timerWakeups: this.clock.wakeups,
      workDoneWaits: this.frames.waits,
      workDoneLatency: this.frames.latency.snapshot(),
      stalledFrameRequests: this.stalledFrameRequests,
      frameLatency: {
        focused: this.focusedLatency.snapshot(),
        background: this.backgroundLatency.snapshot(),
      },
      deviceRecoveries: this.deviceRecoveries,
      recoveryPending:
        this.recovering !== null || this.pendingRecoveryReason !== null,
      pendingSurfaces: this.dirtySurfaces.size,
      windowFocused: this.windowFocused,
      targetFrameIntervalMs: terminalFrameIntervalMs(
        this.windowFocused,
        this.hasFocusedSurface(),
      ),
      frameScheduled: this.clock.scheduled,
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
    this.clock.cancel();
    this.dirtySurfaces.clear();
    this.renderSurfaces.clear();
    this.surfaces.clear();
    this.atlases.dispose();
    this.windows.dispose();
    this.releaseDevice();
  }

  /**
   * Occlusion and sleep pause: no frame is scheduled and surfaces cancel their timers, but every
   * canvas, buffer and atlas texture stays exactly as it is (see WebGpuWindowCanvas for why).
   */
  private readonly handleVisibility = ({
    visible,
  }: WindowPresentation): void => {
    if (visible && (this.pendingRecoveryReason || this.recovering)) {
      if (this.pendingRecoveryReason)
        void this.recoverDevice(this.pendingRecoveryReason);
      return;
    }
    if (!visible) this.clock.cancel();
    this.frames.updateTimer();
    for (const surface of this.surfaces) {
      surface.handleVisibilityChange(visible);
    }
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
    this.clock.cancel();
    this.requestFrame();
  };

  private canDraw(): boolean {
    return (
      this.dirtySurfaces.size > 0 &&
      !this.disposed &&
      !this.fatalError &&
      !this.recovering &&
      !this.pendingRecoveryReason &&
      this.frames.inFlight < MAX_IN_FLIGHT_FRAMES &&
      terminalWindowPresentation().visible
    );
  }

  private requestFrame(): void {
    if (
      this.frames.inFlight >= MAX_IN_FLIGHT_FRAMES &&
      this.dirtySurfaces.size > 0
    )
      this.stalledFrameRequests += 1;
    if (this.clock.framePending || !this.canDraw()) return;
    const now = performance.now();
    const plan = this.pacer.plan(this.dirtySurfaces, this.windowFocused, now);
    this.clock.follow(plan, now);
  }

  private flushFrame(frameAt = performance.now()): void {
    const benchStart = __TYLLER_BENCH__ ? performance.now() : 0;
    this.pacer.frameStarted(frameAt);
    this.animationFrames += 1;
    if (!this.canDraw()) return;
    const batch = this.dirtySurfaces;
    this.dirtySurfaces = this.renderSurfaces;
    this.renderSurfaces = batch;
    try {
      const resources = this.resources();
      // Layout first: backing stores are committed and every pane's rectangle recomputed, so a
      // pane that moved can prepare against its new rectangle in this very frame whatever its
      // pace. Reads no DOM, except the occasional geometry check.
      const starts = this.windows.layout(
        frameAt,
        this.surfaces,
        batch,
        this.movedSurfaces,
      );
      const changed = new Set<WebGpuWindowCanvas>();
      let due = 0;
      // Flushes happen before any surface prepares, so no upload in this frame
      // can read indices that a later flush would invalidate.
      this.atlases.applyFlushes(batch, this.movedSurfaces);
      const budget = createRasterBudget(RASTER_BUDGET_MS);

      for (const surface of batch) {
        if (!this.surfaces.has(surface)) continue;
        if (
          !this.movedSurfaces.has(surface) &&
          !this.pacer.due(surface, this.windowFocused, frameAt)
        ) {
          this.dirtySurfaces.add(surface);
          continue;
        }
        due += 1;
        const waited = this.pacer.waited(surface, frameAt);
        if (waited !== undefined)
          (surface.isFocused()
            ? this.focusedLatency
            : this.backgroundLatency
          ).record(waited);
        // Before preparing: a change the upload itself schedules (a glyph backlog) is a new wait.
        this.pacer.settled(surface);
        try {
          if (surface.prepareFrame(resources, budget)) {
            this.pacer.presented(surface, frameAt);
            const target = this.windows.of(surface);
            if (target) changed.add(target);
          }
        } catch (error) {
          surface.handleRuntimeError(toError(error));
        }
      }
      this.movedSurfaces.clear();
      // A pane that grew the shared atlas retired textures and the glyph table the other panes'
      // bind groups still name, whether or not those panes prepared in this frame. Rebind them
      // before anything is encoded and before the retired resources are released.
      this.atlases.rebindUsers(resources);

      if (due === 0) this.idleAnimationFrames += 1;
      // One command buffer for every window; a window with nothing new draws nothing and
      // acquires no texture.
      const revealed: WebGpuRuntimeSurface[] = [];
      const encoder = this.windows.encode(starts, changed, resources, revealed);
      if (encoder) {
        resources.device.queue.submit([encoder.finish()]);
        this.frames.submitted += 1;
        if (__TYLLER_BENCH__) {
          const now = performance.now();
          smoothHooks()?.frame(now, now - benchStart);
        }
        this.gcMirror.noteFrame();
        this.frames.frameSubmitted(revealed);
      }
      this.atlases.releaseRetired(encoder ? this.frames : null);
    } catch (error) {
      this.disable(toError(error));
    }
    batch.clear();
    this.atlases.reapLeftover();
    this.requestFrame();
  }

  private hasFocusedSurface(): boolean {
    for (const surface of this.surfaces) {
      if (surface.isFocused()) return true;
    }
    return false;
  }

  private recoverDevice(reason: string): Promise<void> {
    if (this.disposed || this.fatalError) return Promise.resolve();
    if (this.recovering) return this.recovering;
    this.clock.cancel();
    if (!this.pendingRecoveryReason) {
      this.pendingRecoveryReason = reason;
      for (const surface of this.surfaces) surface.handleDeviceLoss();
      this.atlases.suspend();
      this.releaseDevice();
    }
    if (!terminalWindowPresentation().visible) return Promise.resolve();
    this.pendingRecoveryReason = null;
    this.recovering = (async () => {
      try {
        await this.gpu.initialize();
        this.deviceRecoveries += 1;
        const state = terminalWindowPresentation();
        for (const surface of this.surfaces) {
          surface.handleVisibilityChange(state.visible);
          this.dirtySurfaces.add(surface);
        }
      } catch (error) {
        if (!this.disposed)
          this.disable(
            new Error(
              `WebGPU recovery failed after ${reason}: ${toError(error).message}`,
            ),
          );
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
    this.clock.cancel();
    this.dirtySurfaces.clear();
    this.renderSurfaces.clear();
    for (const surface of [...this.surfaces]) {
      surface.handleRuntimeError(error);
    }
    this.atlases.clear();
    // The runtime never presents again, so its canvases have no further use.
    this.windows.dispose();
    this.releaseDevice();
  }

  /**
   * Drops the device. Window canvases stay in place and are reconfigured for the next
   * generation (`WebGpuWindowCanvas.reconfigure`), because destroying a presented one would
   * leave its swapchain behind.
   */
  private releaseDevice(): void {
    this.frames.abandon();
    this.gpu.release();
  }

  private assertHealthy(): void {
    if (this.fatalError) {
      throw new Error(
        `WebGPU terminal runtime is disabled: ${this.fatalError.message}`,
      );
    }
  }

  private assertLive(): void {
    if (this.disposed) throw new Error("WebGPU terminal runtime is disposed");
  }
}

let sharedRuntime: WebGpuTerminalRuntime | null = null;
let sharedRuntimePromise: Promise<WebGpuTerminalRuntime> | null = null;

export function getWebGpuTerminalRuntime(): Promise<WebGpuTerminalRuntime> {
  sharedRuntimePromise ??= WebGpuTerminalRuntime.create()
    .then((runtime) => {
      sharedRuntime = runtime;
      return runtime;
    })
    .catch((error) => {
      sharedRuntime = null;
      sharedRuntimePromise = null;
      throw error;
    });
  return sharedRuntimePromise;
}

export function webGpuTerminalRuntimeDiagnostics(): WebGpuRuntimeStats | null {
  return sharedRuntime?.diagnostics() ?? null;
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    void sharedRuntimePromise
      ?.then((runtime) => runtime.dispose())
      .catch(() => undefined);
    sharedRuntime = null;
    sharedRuntimePromise = null;
  });
}
