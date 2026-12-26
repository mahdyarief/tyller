import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import type { TerminalSurface } from "@/features/terminal/backend/contracts";
import { noteTerminalHostResize } from "@/core/terminalResizeGesture";
import { subscribeTerminalResizeInteraction } from "@/core/terminalResizeInteraction";
import type { Rgb } from "../core/packedCells";
import type { GhosttySearchController } from "../search/GhosttySearchController";
import { DevicePixelRatioMonitor } from "./DevicePixelRatioMonitor";
import { PaneRenderer } from "./PaneRenderer";
import { PaneWindow } from "./PaneWindow";
import { SurfaceBlink } from "./SurfaceBlink";
import { SurfaceFit } from "./SurfaceFit";
import { SurfaceState } from "./SurfaceState";
import { SurfaceView } from "./SurfaceView";
import type { RasterBudget } from "./TerminalGlyphMap";
import type { TerminalFitBounds } from "./TerminalFitQueue";
import {
  devicePixelScale,
  metricsEqual,
  metricsForScale,
  type TerminalFontMetrics,
  type TerminalGpuTheme,
} from "./terminalVisuals";
import {
  createRasterBudget,
  getWebGpuTerminalRuntime,
  RASTER_BUDGET_MS,
  type WebGpuRuntimeSurface,
  type WebGpuTerminalRuntime,
} from "./WebGpuTerminalRuntime";
import {
  type WebGpuTerminalSurfaceOptions,
  type WebGpuTerminalSurfaceStats,
  observeHost,
  toError,
} from "./webGpuSurfaceDom";

export type {
  WebGpuTerminalSurfaceOptions,
  WebGpuTerminalSurfaceStats,
} from "./webGpuSurfaceDom";

/** App lab: stable id of a surface in the smoothness probe. */
let benchSurfaceSeq = 0;

export class WebGpuTerminalSurface
  implements TerminalSurface, WebGpuRuntimeSurface
{
  readonly backend = "ghostty-webgpu" as const;
  /** App lab: id of this surface in the smoothness probe. */
  readonly benchId = ++benchSurfaceSeq;

  readonly #state: SurfaceState;
  readonly #view: SurfaceView;
  readonly #blink: SurfaceBlink;
  readonly #window: PaneWindow;
  readonly #renderer: PaneRenderer;
  readonly #fit: SurfaceFit;
  readonly #resizeObserver: ResizeObserver;
  readonly #pixelRatioMonitor: DevicePixelRatioMonitor;
  readonly #unsubscribeDamage: () => void;
  readonly #unsubscribeResizeInteraction: () => void;
  #disposed = false;

  private constructor(
    private readonly runtime: WebGpuTerminalRuntime,
    private readonly options: WebGpuTerminalSurfaceOptions,
  ) {
    const state = new SurfaceState(
      metricsForScale(options.metrics, devicePixelScale()),
      options.theme,
    );
    const schedule = () => this.runtime.schedule(this);
    const scheduleUnlessFitting = () => {
      if (!this.#fit.resizeSync.applying) schedule();
    };
    this.#state = state;
    this.#pixelRatioMonitor = new DevicePixelRatioMonitor(() =>
      this.#fit.fitNow(),
    );
    options.model.setCursorOptions(options.cursorStyle, options.cursorBlink);
    this.#view = new SurfaceView("webgpu", state, options, {
      gridShiftY: () => this.gridShiftY(),
      onSelectionChange: scheduleUnlessFitting,
      onSearchChange: scheduleUnlessFitting,
      onInteraction: () => this.runtime.interact(this),
    });
    this.#blink = new SurfaceBlink(state, options.cursorBlink, true, schedule);
    this.#window = new PaneWindow(runtime, this, state, this.#view.dom.root);
    this.#renderer = new PaneRenderer(
      runtime,
      this,
      state,
      this.#view,
      this.#blink,
      this.#window,
      options,
    );
    this.#fit = new SurfaceFit(
      this.benchId,
      state,
      this.#view,
      this.#window,
      options,
      {
        initialized: () => this.#renderer.initialized,
        resetGpu: () => this.handleRuntimeReset(this.runtime.resources()),
        redraw: () => this.#renderer.requestRedraw(),
        compact: () => this.#renderer.requestCompaction(),
        schedule,
      },
    );

    this.#resizeObserver = new ResizeObserver((entries) => {
      const entry = entries[entries.length - 1];
      if (!entry) return;
      noteTerminalHostResize(this);
      this.#fit.observed(entry);
    });
    this.#unsubscribeDamage = options.model.subscribeDamage(() => {
      if (!state.showing) return;
      this.#blink.cursorVisible = true;
      this.#blink.textVisible = true;
      this.#view.invalidate();
      scheduleUnlessFitting();
      this.#blink.armCursor();
    });
    this.#unsubscribeResizeInteraction = subscribeTerminalResizeInteraction(
      (active) => {
        state.resizeInteractionActive = active;
        if (!active) this.#fit.gestureEnded();
      },
    );
  }

  static async create(
    options: WebGpuTerminalSurfaceOptions,
  ): Promise<WebGpuTerminalSurface> {
    const runtime = await getWebGpuTerminalRuntime();
    return new WebGpuTerminalSurface(runtime, options);
  }

  attach(container: HTMLElement): void {
    this.#assertLive();
    const state = this.#state;
    if (state.host === container) return;
    if (state.host) this.detach();

    state.host = container;
    container.appendChild(this.#view.dom.root);
    observeHost(this.#resizeObserver, container);
    window.addEventListener?.("resize", this.#handleWindowResize);
    this.#pixelRatioMonitor.start();
    this.#view.scrollbarSync.forget();
    if (state.visible) {
      this.#activateGpuResources();
      if (!state.documentSuspended) this.#fit.fitNow();
    }
    this.#view.updateScrollbar();
    this.#renderer.requestRedraw();
    if (state.visible) this.runtime.schedule(this);
  }

  detach(): void {
    if (!this.#state.host) return;
    this.#resizeObserver.disconnect();
    window.removeEventListener?.("resize", this.#handleWindowResize);
    this.#fit.clear();
    this.#pixelRatioMonitor.stop();
    this.#blink.clear();
    this.#deactivateGpuResources();
    this.#view.dom.root.remove();
    this.#state.host = null;
  }

  focus(): void {
    this.#view.focus();
  }

  handleWindowFocus(focused: boolean): void {
    this.#blink.handleWindowFocus(focused);
  }

  setFocused(focused: boolean): void {
    if (this.#state.focused === focused) return;
    this.#state.focused = focused;
    this.#blink.showCursor();
  }

  setVisible(visible: boolean): void {
    const state = this.#state;
    if (state.visible === visible) return;
    state.visible = visible;
    this.#view.scrollbarSync.invalidate();
    this.#view.dom.root.style.visibility = visible ? "visible" : "hidden";
    if (visible) {
      if (!state.documentSuspended) this.#view.search.resume();
      try {
        if (state.host && !this.#renderer.initialized) {
          this.#activateGpuResources();
          if (!state.documentSuspended) this.#fit.fitNow();
        }
      } catch (error) {
        this.options.onError(toError(error));
        return;
      }
      this.#renderer.requestRedraw();
      this.runtime.schedule(this);
      this.#blink.armCursor();
    } else {
      this.#blink.clear();
      this.#blink.textVisible = true;
      this.#view.suspend();
      this.#deactivateGpuResources();
      this.options.model.releasePresentationResources();
    }
  }

  setCursorOptions(blink: boolean, style: "block" | "underline" | "bar"): void {
    this.options.model.setCursorOptions(style, blink);
    this.#blink.cursorBlinking = blink;
    this.#blink.showCursor();
  }

  setTheme(theme: TerminalGpuTheme): void {
    this.#state.theme = theme;
    this.#window.paintBackground();
    this.#renderer.requestRedraw();
    this.runtime.schedule(this);
  }

  setFontMetrics(metrics: TerminalFontMetrics): void {
    const state = this.#state;
    const next = metricsForScale(metrics, devicePixelScale());
    if (metricsEqual(state.metrics, next)) return;
    state.metrics = next;
    if (state.documentSuspended) {
      // Paused: the canvas stays configured and sized. The buffers and the atlas lease are tied to
      // the old metrics, so they are rebuilt when presentation resumes.
      this.#renderer.release();
      return;
    }
    if (state.host && this.#renderer.initialized) {
      this.handleRuntimeReset(this.runtime.resources());
      this.#fit.fitNow();
      this.#renderer.requestRedraw();
      this.runtime.schedule(this);
    }
    this.#view.updateScrollbar();
  }

  /** CSS-pixel cell size (device cell / ratio); hit-testing and overlays use it. */
  cellSize(): { readonly width: number; readonly height: number } {
    return this.#view.cellSize();
  }

  /**
   * CSS pixels the drawn grid is moved up inside the pane while it waits for a resize gesture to
   * end (see `PaneRenderer.gridShift`). Hit-testing adds it to the pointer's offset, so a click
   * lands on the cell that is drawn under it.
   */
  gridShiftY(): number {
    return this.#renderer.shiftY / this.#state.metrics.scale;
  }

  setCursorEnabled(enabled: boolean): void {
    if (this.#blink.cursorEnabled === enabled) return;
    this.#blink.cursorEnabled = enabled;
    this.#blink.showCursor();
  }

  getSelection(): string | null {
    return this.#view.selectionText();
  }

  getSelectionAsync(): Promise<string> | null {
    return this.#view.selectionTextAsync();
  }

  searchController(): GhosttySearchController {
    return this.#view.search;
  }

  inputElement(): HTMLTextAreaElement {
    return this.#view.dom.input;
  }

  eventTarget(): HTMLElement {
    return this.#view.dom.root;
  }

  requestFrame(): void {
    this.runtime.schedule(this);
  }

  isFocused(): boolean {
    return this.#state.focused;
  }

  /** The window canvas can draw this pane: it prepared a frame and its bindings exist. */
  drawable(): boolean {
    return (
      !this.#disposed &&
      this.#state.visible &&
      this.#renderer.drawable &&
      this.#window.joined
    );
  }

  rebindAtlas(resources: WebGpuSharedResources): void {
    if (!this.#disposed) this.#renderer.rebindAtlas(resources);
  }

  background(): Rgb {
    return this.#state.theme.background;
  }

  /** Called inside the window pass; viewport and scissor already cover the pane's rectangle. */
  encode(pass: GPURenderPassEncoder, resources: WebGpuSharedResources): void {
    this.#renderer.encode(pass, resources);
  }

  handleCanvasRevealed(): void {
    this.#window.reveal();
  }

  /**
   * Uploads what changed (cells, glyphs, search mask, uniform) and says whether the pane's pixels
   * differ from what the window canvas last drew. Draws nothing: the window canvas redraws every
   * visible pane in one pass when any of them changed.
   */
  prepareFrame(
    resources: WebGpuSharedResources,
    budget: RasterBudget = createRasterBudget(RASTER_BUDGET_MS),
  ): boolean {
    if (
      this.#disposed ||
      !this.#state.visible ||
      this.#state.documentSuspended ||
      !this.#window.joined ||
      !this.#renderer.ready
    ) {
      return false;
    }
    if (resources.generation !== this.#renderer.runtimeGeneration) {
      this.handleRuntimeReset(resources);
      // The replacement buffers have no fitted size yet.
      this.#fit.fitNow(undefined, false);
    }
    this.#fit.applyQueued();
    if (this.options.model.deferPresentation()) {
      // The previous frame stays on screen (a synchronized update, or a prompt being redrawn
      // after a resize); only the pane's rectangle may still have moved under it.
      return this.#renderer.refreshHeldViewport(resources.device);
    }
    this.#view.sync();
    return this.#renderer.prepare(resources, budget, this.#fit.gridHeld);
  }

  handleRuntimeReset(resources: WebGpuSharedResources): void {
    if (!this.#state.host || this.#disposed || this.#state.documentSuspended)
      return;
    this.#renderer.release();
    this.#renderer.initialize(resources);
  }

  handleRuntimeError(error: Error): void {
    // The window canvas may be gone before the fallback renderer exists: cover it with the
    // theme colour instead of leaving a transparent pane over nothing.
    this.#window.cover();
    this.options.onError(error);
  }

  /**
   * Window occlusion, sleep and a lost GPU device all stop here. Pausing cancels timers and
   * rendering and releases nothing: the window canvas keeps its configuration and size, because
   * destroying or shrinking a presented WebGPU canvas makes WebKit retain its swapchain.
   */
  handleVisibilityChange(visible: boolean): void {
    const state = this.#state;
    if (!visible) {
      state.documentSuspended = true;
      this.#blink.clear();
      this.#view.suspend();
      return;
    }
    if (!state.documentSuspended) return;
    state.documentSuspended = false;
    this.#blink.cursorVisible = true;
    this.#blink.textVisible = true;
    if (state.visible && state.host) {
      try {
        if (!this.#renderer.initialized)
          this.#renderer.initialize(this.runtime.resources());
        this.#fit.fitNow();
      } catch (error) {
        this.options.onError(toError(error));
        return;
      }
    }
    this.#renderer.requestPresentation();
    this.#window.invalidate();
    if (state.visible) this.#view.search.resume();
    this.#blink.armCursor();
    this.#blink.syncText();
    this.runtime.schedule(this);
  }

  /**
   * The GPU device is gone: buffers and the atlas lease belong to it and are dropped now, the
   * window canvas is kept and pointed at the replacement device when presentation resumes.
   */
  handleDeviceLoss(): void {
    this.handleVisibilityChange(false);
    this.#renderer.release();
    // Reconfiguring the canvas for the replacement device clears it; the pane covers that
    // until the window canvas shows its first frame again (`WebGpuWindowCanvas.reconfigure`).
    this.#window.cover();
  }

  recoverFit(
    bounds: TerminalFitBounds,
    scale: number,
    missedResize: boolean,
  ): boolean {
    return this.#fit.recover(bounds, scale, missedResize);
  }

  diagnostics(): WebGpuTerminalSurfaceStats {
    const { metrics, visible, documentSuspended, focused } = this.#state;
    return {
      ...this.#renderer.diagnostics(),
      frames: this.#renderer.frameCount,
      viewport: this.#window.rect(),
      gridResizes: this.#fit.gridResizes,
      deferredGridResizes: this.#fit.deferredGridResizes,
      // The swapchain belongs to the window canvas; see the runtime's `canvases`.
      canvasColorBytes: 0,
      estimatedSwapchainBytes: 0,
      cols: this.options.model.cols,
      rows: this.options.model.rows,
      scale: metrics.scale,
      deviceCellWidth: metrics.deviceCellWidth,
      deviceCellHeight: metrics.deviceCellHeight,
      visible,
      documentSuspended,
      focused,
      fit: this.#fit.queue.diagnostics(),
    };
  }

  dispose(): void {
    if (this.#disposed) return;
    this.detach();
    this.#disposed = true;
    this.#unsubscribeDamage();
    this.#unsubscribeResizeInteraction();
    this.#view.dispose();
  }

  readonly #handleWindowResize = (): void => {
    this.#fit.request();
  };

  #activateGpuResources(): void {
    const { host, documentSuspended } = this.#state;
    if (!host) return;
    this.#window.join(host);
    if (documentSuspended || this.#renderer.initialized) return;
    try {
      this.#renderer.initialize(this.runtime.resources());
    } catch (error) {
      this.#deactivateGpuResources();
      throw error;
    }
  }

  #deactivateGpuResources(): void {
    this.#window.leave();
    this.#renderer.release();
  }

  #assertLive(): void {
    if (this.#disposed) throw new Error("WebGPU terminal surface is disposed");
  }
}
