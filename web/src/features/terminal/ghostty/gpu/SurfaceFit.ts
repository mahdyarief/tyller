import { smoothHooks } from "@/core/smoothHooks";
import type { PaneWindow } from "./PaneWindow";
import { SurfaceResizeSync } from "./SurfaceResizeSync";
import type { SurfaceState } from "./SurfaceState";
import type { SurfaceView } from "./SurfaceView";
import { type TerminalFitBounds, TerminalFitQueue } from "./TerminalFitQueue";
import {
  fitTerminalViewport,
  TERMINAL_RIGHT_GUTTER_CSS_PX,
} from "./terminalFit";
import { devicePixelScale, metricsForScale } from "./terminalVisuals";
import { MAX_WEBGPU_SURFACE_CELLS } from "./webGpuCellBuffer";
import type { WebGpuTerminalSurfaceOptions } from "./webGpuSurfaceDom";

type SurfaceFitHooks = {
  /** The pane has buffers to fit. */
  readonly initialized: () => boolean;
  /** Rebuilds the atlas and the buffers for new font metrics. */
  readonly resetGpu: () => void;
  readonly redraw: () => void;
  /** Redraws, and lets the cell buffer shrink. */
  readonly compact: () => void;
  readonly schedule: () => void;
};

/** Keeps a WebGPU pane's rectangle and grid in step with its host. */
export class SurfaceFit {
  readonly queue = new TerminalFitQueue();
  readonly resizeSync: SurfaceResizeSync;
  gridResizes = 0;
  deferredGridResizes = 0;
  private compactAfterResize = false;
  /** The host has a size the grid has not followed yet (a resize gesture is live). */
  private gridHeldValue = false;

  constructor(
    private readonly benchId: number,
    private readonly state: SurfaceState,
    private readonly view: SurfaceView,
    private readonly window: PaneWindow,
    private readonly options: WebGpuTerminalSurfaceOptions,
    private readonly hooks: SurfaceFitHooks,
  ) {
    this.resizeSync = new SurfaceResizeSync(options.model, options.onResize);
  }

  get gridHeld(): boolean {
    return this.gridHeldValue;
  }

  observed(entry: ResizeObserverEntry): void {
    const bounds = this.boundsFromEntry(entry);
    if (__TYLLER_BENCH__) this.benchWant(bounds);
    this.request(bounds);
  }

  request(bounds?: TerminalFitBounds): void {
    if (!this.state.host) return;
    // The pane's rectangle in the window canvas follows the layout at once; the grid follows
    // when the resize gesture ends.
    const measured = bounds ?? this.measureHost();
    this.reportBounds(measured);
    this.queue.request(measured);
    this.hooks.schedule();
  }

  recover(
    bounds: TerminalFitBounds,
    scale: number,
    missedResize: boolean,
  ): boolean {
    if (!missedResize && this.state.metrics.scale === scale) return false;
    // Keep an observer's exact device bounds unless its host has changed since.
    // prepareFrame applies the fit and refreshes the atlas before uploading cells.
    if (missedResize || !this.queue.pending) this.queue.request(bounds);
    return true;
  }

  gestureEnded(): void {
    // The grid follows the final size once (one reflow, one SIGWINCH) and what the drag grew
    // is compacted. The host is measured when the fit runs, in the next frame, not now: the
    // last pointer move may not have been laid out yet.
    this.compactAfterResize = true;
    this.queue.request();
    this.hooks.schedule();
  }

  clear(): void {
    this.queue.clear();
    this.gridHeldValue = false;
  }

  applyQueued(): void {
    if (!this.state.host) return;
    const { model } = this.options;
    const bounds = this.queue.take(() => this.measureHost());
    if (bounds) {
      this.fitNow(bounds, false, true);
    }
    // Compact the model before borrowing its cell view. Keep the GPU buffer
    // drawable until both the prompt and the new glyphs are ready to upload.
    if (
      this.compactAfterResize &&
      !this.state.resizeInteractionActive &&
      !model.presentationSuppressed()
    ) {
      this.compactAfterResize = false;
      model.compactPresentationResources();
      this.hooks.compact();
    }
  }

  /**
   * Fits the grid to the host. `observed` fits come from the host changing size (observer,
   * window resize): while a resize gesture is live they leave the grid and the PTY alone (the
   * pane's rectangle follows the pointer, the existing grid is drawn in it, see
   * `PaneRenderer.gridShift`) and the final size is applied once when the gesture ends. Every
   * other caller applies at once.
   */
  fitNow(
    measuredBounds?: TerminalFitBounds,
    scheduleRender = true,
    observed = false,
  ): void {
    const { state, view } = this;
    const { model } = this.options;
    if (!state.showing || !this.window.joined || !this.hooks.initialized())
      return;
    this.queue.clear();
    const bounds = measuredBounds ?? this.measureHost();
    this.reportBounds(bounds);
    const scale = devicePixelScale();
    view.scrollbarSync.invalidate();
    view.scrollbarViewportHeight = Math.round(bounds.height);
    if (scale !== state.metrics.scale) {
      // New ratio: re-measure the font, then rebuild atlas and buffers.
      state.metrics = metricsForScale(state.metrics, scale);
      this.hooks.resetGpu();
    }
    const fit = fitTerminalViewport(
      bounds.width,
      bounds.height,
      state.metrics,
      bounds.device,
      TERMINAL_RIGHT_GUTTER_CSS_PX,
    );
    if (!fit || !this.window.joined) return;
    const { cols, rows, pixelWidth, pixelHeight } = fit;
    if (cols * rows > MAX_WEBGPU_SURFACE_CELLS) {
      this.options.onError(
        new Error(
          `Terminal surface exceeds ${MAX_WEBGPU_SURFACE_CELLS} visible cells`,
        ),
      );
      return;
    }

    if (observed && state.resizeInteractionActive) {
      this.gridHeldValue = true;
      this.deferredGridResizes += 1;
      return;
    }
    const benchStart = __TYLLER_BENCH__ ? performance.now() : 0;
    const outcome = this.resizeSync.request(cols, rows);
    if (__TYLLER_BENCH__) {
      const now = performance.now();
      smoothHooks()?.have(
        this.benchId,
        now,
        model.cols,
        model.rows,
        outcome === "applied",
        now - benchStart,
      );
    }
    this.gridHeldValue = false;
    const changed = outcome === "applied";
    if (changed) {
      this.gridResizes += 1;
      view.selection.reconcile();
    }
    if (changed || model.nativeInput)
      model.setPixelSize(pixelWidth, pixelHeight);
    if (changed) this.hooks.redraw();
    view.updateScrollbar();
    if (scheduleRender && changed) this.hooks.schedule();
  }

  /** Tells the window canvas where the host is; the canvas turns it into device pixels. */
  private reportBounds(bounds: TerminalFitBounds): void {
    if (bounds.left === undefined || bounds.top === undefined) return;
    this.window.setBounds({
      left: bounds.left,
      top: bounds.top,
      width: bounds.width,
      height: bounds.height,
    });
  }

  /** App lab only: the grid this host size asks for, for the smoothness probe. */
  private benchWant(bounds: TerminalFitBounds): void {
    if (!__TYLLER_BENCH__) return;
    const fit = fitTerminalViewport(
      bounds.width,
      bounds.height,
      this.state.metrics,
      bounds.device,
      TERMINAL_RIGHT_GUTTER_CSS_PX,
    );
    if (fit)
      smoothHooks()?.want(this.benchId, performance.now(), fit.cols, fit.rows);
  }

  private boundsFromEntry(entry: ResizeObserverEntry): TerminalFitBounds {
    const device = entry.devicePixelContentBoxSize?.[0];
    // Layout is clean inside a ResizeObserver callback, so this read is free.
    const origin = this.view.dom.root.getBoundingClientRect();
    return {
      width: entry.contentRect.width,
      height: entry.contentRect.height,
      device: device
        ? { width: device.inlineSize, height: device.blockSize }
        : undefined,
      left: origin.left,
      top: origin.top,
    };
  }

  private measureHost(): TerminalFitBounds {
    const rect = this.state.host?.getBoundingClientRect() ?? {
      width: 0,
      height: 0,
    };
    const origin = this.view.dom.root.getBoundingClientRect();
    return {
      width: rect.width,
      height: rect.height,
      left: origin.left,
      top: origin.top,
    };
  }
}
