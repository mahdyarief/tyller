import type { GestureGrowth } from "../gpu/CanvasBackingStore";
import {
  type CssSize,
  gestureBackingBound,
  measureGestureBackingEnvironment,
  windowInnerSize,
} from "../gpu/gestureBacking";
import { SurfaceResizeSync } from "../gpu/SurfaceResizeSync";
import type { SurfaceState } from "../gpu/SurfaceState";
import type { SurfaceView } from "../gpu/SurfaceView";
import { TerminalFitQueue } from "../gpu/TerminalFitQueue";
import {
  fitTerminalViewport,
  TERMINAL_RIGHT_GUTTER_CSS_PX,
} from "../gpu/terminalFit";
import { devicePixelScale, metricsForScale } from "../gpu/terminalVisuals";
import type { WebGlCellRenderer } from "./WebGlCellRenderer";
import {
  MAX_SURFACE_CELLS,
  WEBGL_MAX_BACKING_DIMENSION,
  type WebGlTerminalSurfaceOptions,
} from "./webGlSurfaceDom";

type WebGlSurfaceFitHooks = {
  readonly renderer: () => WebGlCellRenderer | null;
  /** Leases a renderer for the new pixel ratio; false when that failed and was handled. */
  readonly replaceRenderer: () => boolean;
  readonly schedule: () => void;
};

/** Keeps a WebGL surface's grid and canvas in step with its host. */
export class WebGlSurfaceFit {
  readonly queue = new TerminalFitQueue();
  readonly resizeSync: SurfaceResizeSync;
  scale = 1;
  /** The window's inner size when the current gesture began; a change means the window is the one moving. */
  private gestureStartInner: CssSize = windowInnerSize();
  private compactAfterResize = false;

  constructor(
    private readonly state: SurfaceState,
    private readonly view: SurfaceView,
    private readonly options: WebGlTerminalSurfaceOptions,
    private readonly hooks: WebGlSurfaceFitHooks,
  ) {
    this.resizeSync = new SurfaceResizeSync(options.model, options.onResize);
  }

  gestureStarted(): void {
    this.gestureStartInner = windowInnerSize();
  }

  /** The grid follows the final size once and the backing shrinks to fit it. */
  gestureEnded(): void {
    this.compactAfterResize = true;
    this.queue.request();
    this.hooks.schedule();
  }

  request(bounds?: Pick<DOMRectReadOnly, "width" | "height">): void {
    if (!this.state.host) return;
    this.queue.request(bounds);
    this.hooks.schedule();
  }

  applyQueued(): void {
    if (!this.state.host) return;
    const bounds = this.queue.take(
      () => this.state.host?.getBoundingClientRect() ?? { width: 0, height: 0 },
    );
    if (bounds) {
      this.fitNow(bounds, false, true);
    }
    if (this.compactAfterResize && !this.state.resizeInteractionActive) {
      this.compactAfterResize = false;
      this.options.model.compactPresentationResources();
      this.hooks.renderer()?.resetModel();
    }
  }

  /**
   * Fits the grid to the host. `observed` fits come from the host changing size: while a resize
   * gesture is live they keep the grid, the PTY and the renderer as they are (the host clips
   * or pads the canvas) and the final size is applied once when the gesture ends (see
   * `TerminalResizeSync`). Every other caller applies at once.
   */
  fitNow(
    measuredBounds?: Pick<DOMRectReadOnly, "width" | "height">,
    scheduleRender = true,
    observed = false,
  ): void {
    if (
      !this.state.host ||
      !this.hooks.renderer() ||
      this.state.documentSuspended
    )
      return;
    this.queue.clear();
    if (devicePixelScale() !== this.scale) {
      this.syncScale();
      if (!this.hooks.replaceRenderer()) return;
    }

    const bounds = measuredBounds ?? this.state.host.getBoundingClientRect();
    this.view.scrollbarSync.invalidate();
    this.view.scrollbarViewportHeight = Math.round(bounds.height);
    const fit = fitTerminalViewport(
      bounds.width,
      bounds.height,
      this.state.metrics,
      undefined,
      TERMINAL_RIGHT_GUTTER_CSS_PX,
    );
    if (!fit) return;
    const { cols, rows, pixelWidth, pixelHeight } = fit;
    if (cols * rows > MAX_SURFACE_CELLS) {
      this.options.onError(
        new Error(
          `Terminal surface exceeds ${MAX_SURFACE_CELLS} visible cells`,
        ),
      );
      return;
    }

    if (observed && this.state.resizeInteractionActive) {
      return;
    }
    const outcome = this.resizeSync.request(cols, rows);
    const changed = outcome === "applied";
    if (changed) this.view.selection.reconcile();
    const rendererChanged =
      this.hooks
        .renderer()
        ?.resize(
          cols,
          rows,
          this.state.resizeInteractionActive,
          this.gestureGrowth(),
        ) ?? false;
    if (changed || rendererChanged) {
      this.options.model.setPixelSize(pixelWidth, pixelHeight);
    }
    this.view.updateScrollbar();
    if (scheduleRender && (changed || rendererChanged)) {
      this.hooks.schedule();
    }
  }

  /** Inside a drag the backing never shrinks and grows once, to the bound the drag cannot exceed. */
  private gestureGrowth(): GestureGrowth | undefined {
    const host = this.state.host;
    if (!this.state.resizeInteractionActive || !host) return undefined;
    return () =>
      gestureBackingBound(
        measureGestureBackingEnvironment(
          host,
          this.gestureStartInner,
          this.scale,
          WEBGL_MAX_BACKING_DIMENSION,
        ),
      );
  }

  /** Adopts the current ratio and re-measures the font at it. */
  syncScale(): void {
    this.scale = devicePixelScale();
    this.state.metrics = metricsForScale(this.state.metrics, this.scale);
  }
}
