import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import { terminalWindowFocused } from "@/core/renderScheduling";
import { bindTerminalInteraction } from "@/features/terminal/ghostty/input/terminalInteraction";
import { TerminalScrollbarSync } from "@/features/terminal/ghostty/gpu/terminalScrollbar";
import { terminalWindowPresentation } from "@/core/windowPresentation";
import type { TerminalSurface } from "@/features/terminal/backend/contracts";
import { isPrimaryModifierPressed } from "@/core/platform";
import { noteTerminalHostResize } from "@/core/terminalResizeGesture";
import { subscribeTerminalResizeInteraction, terminalResizeInteractionActive } from "@/core/terminalResizeInteraction";
import { TerminalResizeSync } from "@/features/terminal/lib/terminalResizeSync";
import { type DeferredTerminalLinks, deferTerminalLinks } from "../core/terminalLinksLoader";
import type { Rgb } from "../core/packedCells";
import { GhosttySearchController } from "../search/GhosttySearchController";
import { TerminalSelectionController } from "../selection/TerminalSelectionController";
import { DevicePixelRatioMonitor } from "./DevicePixelRatioMonitor";
import type { RasterBudget } from "./GlyphMap";
import { TerminalFitQueue, type TerminalFitBounds } from "./TerminalFitQueue";
import { devicePixelScale, metricsEqual, metricsForScale, rgbToCss, type TerminalFontMetrics, type TerminalGpuTheme } from "./terminalVisuals";
import { currentTextContrast, type TextContrast } from "./textContrast";
import { createRasterBudget, getWebGpuTerminalRuntime, RASTER_BUDGET_MS, type WebGpuRuntimeSurface, type WebGpuTerminalRuntime } from "./WebGpuTerminalRuntime";
import type { PaneBinding } from "./WebGpuWindowCanvas";
import { createWebGpuSurfaceElements, observeHost, toError, type WebGpuTerminalSurfaceOptions, type WebGpuTerminalSurfaceStats } from "./webGpuSurfaceDom";
import { WebGpuSurfaceBlink } from "./webGpuSurfaceBlink";
import { WebGpuSurfaceBuffers } from "./webGpuSurfaceBuffers";
import { boundsFromResizeEntry, buildWebGpuSurfaceStats, fitWebGpuHost, measureHostBounds, prepareWebGpuFrameBody, reportBenchWant } from "./webGpuSurfaceFit";

export type { WebGpuTerminalSurfaceOptions, WebGpuTerminalSurfaceStats };

/** App lab: stable id of a surface in the smoothness probe. */
let benchSurfaceSeq = 0;

export class WebGpuTerminalSurface implements TerminalSurface, WebGpuRuntimeSurface {
  readonly backend = "ghostty-webgpu" as const;
  /** App lab: id of this surface in the smoothness probe. */
  readonly benchId = ++benchSurfaceSeq;

  #binding: PaneBinding | null = null;
  readonly #input: HTMLTextAreaElement;
  readonly #root: HTMLDivElement;
  readonly #scrollbar: HTMLDivElement;
  readonly #scrollbarContent: HTMLDivElement;
  readonly #resizeObserver: ResizeObserver;
  readonly #unsubscribeDamage: () => void;
  readonly #unsubscribeResizeInteraction: () => void;
  readonly #unsubscribeInteraction: () => void;
  readonly #selection: TerminalSelectionController;
  readonly #search: GhosttySearchController;
  readonly #pixelRatioMonitor: DevicePixelRatioMonitor;
  readonly #fitQueue = new TerminalFitQueue();
  readonly #resizeSync: TerminalResizeSync;
  readonly #blink: WebGpuSurfaceBlink;
  readonly #buffers = new WebGpuSurfaceBuffers();
  /** Newest host measurement the grid has not followed yet (a resize gesture is live). */
  #heldBounds: TerminalFitBounds | null = null;
  #gridResizeCount = 0;
  #deferredGridResizeCount = 0;
  #theme: TerminalGpuTheme;
  #metrics: TerminalFontMetrics;
  #contrast: TextContrast;
  #host: HTMLElement | null = null;
  #visible = true;
  readonly #scrollbarSync = new TerminalScrollbarSync();
  #scrollbarViewportHeight = 0;
  #focused = false;
  #documentSuspended = !terminalWindowPresentation().visible;
  #runtimeRegistered = false;
  #resizeInteractionActive = terminalResizeInteractionActive();
  #compactAfterResize = false;
  #compactCells = false;
  #windowFocused = terminalWindowFocused();
  #frameCount = 0;
  #contentRevision: number;
  readonly #links: DeferredTerminalLinks;
  #applyingFit = false;
  #disposed = false;
  /** The window canvas has shown this pane's first frame; until then its DOM covers the canvas. */
  #revealed = false;

  private constructor(
    private readonly runtime: WebGpuTerminalRuntime,
    private readonly options: WebGpuTerminalSurfaceOptions,
  ) {
    this.#metrics = metricsForScale(options.metrics, devicePixelScale());
    this.#contrast = currentTextContrast();
    this.#theme = options.theme;
    this.#blink = new WebGpuSurfaceBlink(options.cursorBlink, {
      isWindowFocused: () => this.#windowFocused,
      isDocumentSuspended: () => this.#documentSuspended,
      isFocused: () => this.#focused,
      isVisible: () => this.#visible,
      isAttached: () => this.#host !== null,
      schedule: () => this.runtime.schedule(this),
    });
    this.#pixelRatioMonitor = new DevicePixelRatioMonitor(() => this.#resizeToHost());
    this.#resizeSync = new TerminalResizeSync({
      model: {
        get cols() { return options.model.cols; },
        get rows() { return options.model.rows; },
        resize: (cols, rows) => {
          this.#applyingFit = true;
          try { options.model.resize(cols, rows); } finally { this.#applyingFit = false; }
        },
      },
      notify: options.onResize,
    });
    options.model.setCursorOptions(options.cursorStyle, options.cursorBlink);
    this.#contentRevision = options.model.revision();
    const elements = createWebGpuSurfaceElements(this.#theme);
    this.#input = elements.input;
    this.#root = elements.root;
    this.#scrollbar = elements.scrollbar;
    this.#scrollbarContent = elements.scrollbarContent;

    this.#unsubscribeInteraction = bindTerminalInteraction(this.#root, this.#handleInteraction);
    this.#selection = new TerminalSelectionController({
      model: options.model, target: this.#root,
      cellSize: () => this.cellSize(), gridShiftY: () => this.gridShiftY(),
      shouldIgnoreTarget: (target) => target instanceof Node && this.#scrollbar.contains(target),
      onChange: () => { if (!this.#applyingFit) this.runtime.schedule(this); },
    });
    this.#root.style.cursor = "text";
    this.#links = deferTerminalLinks({
      target: this.#root, keyTarget: window, isModifier: isPrimaryModifierPressed,
      model: options.model, scrollbar: this.#scrollbar,
      geometry: () => ({
        cellWidth: this.#metrics.cellWidth, cellHeight: this.#metrics.cellHeight,
        shiftY: this.gridShiftY(), color: rgbToCss(this.#theme.foreground),
      }),
      onActivate: (hit) => options.onOpenLink?.(hit),
    });
    this.#search = new GhosttySearchController(options.model, () => {
      if (!this.#applyingFit) this.runtime.schedule(this);
    });
    this.#resizeObserver = new ResizeObserver((entries) => {
      const entry = entries[entries.length - 1];
      if (!entry) return;
      noteTerminalHostResize(this);
      const bounds = boundsFromResizeEntry(entry, this.#root);
      if (__TYLLER_BENCH__) reportBenchWant(this.benchId, bounds, this.#metrics);
      this.#queueFit(bounds);
    });
    this.#unsubscribeDamage = options.model.subscribeDamage(() => {
      if (!this.#visible || this.#documentSuspended || !this.#host) return;
      this.#blink.cursorVisible = true;
      this.#blink.textBlinkVisible = true;
      this.#links.invalidate();
      this.#search.invalidate();
      if (!this.#applyingFit) this.runtime.schedule(this);
      this.#blink.armCursorBlink();
    });
    this.#unsubscribeResizeInteraction = subscribeTerminalResizeInteraction((active) => {
      this.#resizeInteractionActive = active;
      if (active) return;
      this.#compactAfterResize = true;
      this.#fitQueue.request();
      this.runtime.schedule(this);
    });
    this.#root.addEventListener("pointerdown", this.#handlePointerDown);
    this.#scrollbar.addEventListener("scroll", this.#handleScroll);
  }

  static async create(options: WebGpuTerminalSurfaceOptions): Promise<WebGpuTerminalSurface> {
    return new WebGpuTerminalSurface(await getWebGpuTerminalRuntime(), options);
  }

  attach(container: HTMLElement): void {
    this.#assertLive();
    if (this.#host === container) return;
    if (this.#host) this.detach();
    this.#host = container;
    container.appendChild(this.#root);
    observeHost(this.#resizeObserver, container);
    window.addEventListener?.("resize", this.#handleWindowResize);
    this.#pixelRatioMonitor.start();
    this.#scrollbarSync.forget();
    if (this.#visible) {
      this.#activateGpuResources();
      if (!this.#documentSuspended) this.#resizeToHost();
    }
    this.#updateScrollbar();
    this.#buffers.forceFullRedraw = true;
    if (this.#visible) this.runtime.schedule(this);
  }

  detach(): void {
    if (!this.#host) return;
    this.#resizeObserver.disconnect();
    window.removeEventListener?.("resize", this.#handleWindowResize);
    this.#fitQueue.clear();
    this.#heldBounds = null;
    this.#pixelRatioMonitor.stop();
    this.#blink.clearAll();
    this.#deactivateGpuResources();
    this.#root.remove();
    this.#host = null;
  }

  focus(): void { if (this.#host && this.#visible) this.#input.focus({ preventScroll: true }); }

  handleWindowFocus(focused: boolean): void {
    this.#windowFocused = focused;
    const wasVisible = this.#blink.cursorVisible;
    const textWasVisible = this.#blink.textBlinkVisible;
    this.#blink.cursorVisible = true;
    this.#blink.armCursorBlink();
    this.#blink.syncTextBlink();
    if ((!wasVisible && this.#blink.nativeCursorVisible) || !textWasVisible) this.runtime.schedule(this);
  }

  setFocused(focused: boolean): void {
    if (this.#focused === focused) return;
    this.#focused = focused;
    this.#blink.cursorVisible = true;
    if (focused) this.#blink.armCursorBlink();
    else this.#blink.clearCursorTimer();
    this.runtime.schedule(this);
  }

  setVisible(visible: boolean): void {
    if (this.#visible === visible) return;
    this.#visible = visible;
    this.#scrollbarSync.invalidate();
    this.#root.style.visibility = visible ? "visible" : "hidden";
    if (visible) {
      if (!this.#documentSuspended) this.#search.resume();
      try {
        if (this.#host && !this.#buffers.uniformBuffer) {
          this.#activateGpuResources();
          if (!this.#documentSuspended) this.#resizeToHost();
        }
      } catch (error) { this.options.onError(toError(error)); return; }
      this.#buffers.forceFullRedraw = true;
      this.runtime.schedule(this);
      this.#blink.armCursorBlink();
    } else {
      this.#blink.clearAll();
      this.#blink.textBlinkVisible = true;
      this.#search.suspend();
      this.#selection.suspend();
      this.#deactivateGpuResources();
      this.options.model.releasePresentationResources();
    }
  }

  setCursorOptions(blink: boolean, style: "block" | "underline" | "bar"): void {
    this.options.model.setCursorOptions(style, blink);
    this.#blink.cursorBlinking = blink;
    this.#blink.cursorVisible = true;
    this.#blink.armCursorBlink();
    this.runtime.schedule(this);
  }

  setTheme(theme: TerminalGpuTheme): void {
    this.#theme = theme;
    this.#updateRootBackground();
    this.#buffers.forceFullRedraw = true;
    this.runtime.schedule(this);
  }

  setFontMetrics(metrics: TerminalFontMetrics): void {
    const next = metricsForScale(metrics, devicePixelScale());
    if (metricsEqual(this.#metrics, next)) return;
    this.#metrics = next;
    if (this.#documentSuspended) { this.#releaseGpuResources(); return; }
    if (this.#host && this.#buffers.uniformBuffer) {
      this.handleRuntimeReset(this.runtime.resources());
      this.#resizeToHost();
      this.#buffers.forceFullRedraw = true;
      this.runtime.schedule(this);
    }
    this.#updateScrollbar();
  }

  cellSize(): { readonly width: number; readonly height: number } {
    return { width: this.#metrics.cellWidth, height: this.#metrics.cellHeight };
  }
  gridShiftY(): number { return (this.#buffers.lastScreenState?.shiftY ?? 0) / this.#metrics.scale; }
  setCursorEnabled(enabled: boolean): void {
    if (this.#blink.cursorEnabled === enabled) return;
    this.#blink.cursorEnabled = enabled;
    this.#blink.cursorVisible = true;
    this.#blink.armCursorBlink();
    this.runtime.schedule(this);
  }
  getSelection(): string | null { this.#selection.reconcile(); return this.#selection.text(); }
  getSelectionAsync(): Promise<string> | null { this.#selection.reconcile(); return this.#selection.textAsync(); }
  searchController(): GhosttySearchController { return this.#search; }
  inputElement(): HTMLTextAreaElement { return this.#input; }
  eventTarget(): HTMLElement { return this.#root; }
  requestFrame(): void { this.runtime.schedule(this); }
  isFocused(): boolean { return this.#focused; }

  drawable(): boolean {
    return (
      !this.#disposed && this.#visible && this.#buffers.hasFrame &&
      !this.#buffers.bindGroupDirty && this.#buffers.bindGroup !== null &&
      !this.#buffers.atlasBindingStale && this.#binding !== null
    );
  }
  rebindAtlas(resources: WebGpuSharedResources): void { if (!this.#disposed) this.#buffers.rebindAtlas(resources); }
  background(): Rgb { return this.#theme.background; }
  encode(pass: GPURenderPassEncoder, resources: WebGpuSharedResources): void { this.#buffers.encode(pass, resources); }
  handleCanvasRevealed(): void { if (!this.#revealed) { this.#revealed = true; this.#updateRootBackground(); } }

  prepareFrame(
    resources: WebGpuSharedResources,
    budget: RasterBudget = createRasterBudget(RASTER_BUDGET_MS),
  ): boolean {
    if (this.#disposed || !this.#visible || this.#documentSuspended || !this.#binding || !this.#buffers.isReady) {
      return false;
    }
    if (resources.generation !== this.#buffers.runtimeGeneration) {
      this.handleRuntimeReset(resources);
      this.#resizeToHost(undefined, false);
    }
    this.#applyQueuedFit();
    const compact = this.#compactCells;
    this.#compactCells = false;
    const drew = prepareWebGpuFrameBody({
      resources, budget, model: this.options.model, binding: this.#binding,
      buffers: this.#buffers, blink: this.#blink, selection: this.#selection, search: this.#search,
      theme: this.#theme, metrics: this.#metrics, contrast: this.#contrast,
      compact, resizeInteractionActive: this.#resizeInteractionActive,
      waitingForGesture: this.#resizeInteractionActive || this.#heldBounds !== null,
      benchId: this.benchId, contentRevision: this.#contentRevision,
      onRevision: (rev) => { this.#contentRevision = rev; },
      invalidateLinks: () => this.#links.invalidate(),
      updateScrollbar: () => this.#updateScrollbar(),
      schedule: () => this.runtime.schedule(this),
      onFrame: this.options.onFrame,
    });
    if (!drew) return false;
    this.#frameCount += 1;
    if (this.#frameCount === 1) this.options.onFirstFrame?.();
    this.options.onFrame?.();
    return true;
  }

  handleRuntimeReset(resources: WebGpuSharedResources): void {
    if (!this.#host || this.#disposed || this.#documentSuspended) return;
    this.#releaseGpuResources();
    this.#initializeGpuResources(resources);
    this.#buffers.forceFullRedraw = true;
  }
  handleRuntimeError(error: Error): void { this.#coverCanvas(); this.options.onError(error); }

  handleVisibilityChange(visible: boolean): void {
    if (!visible) {
      this.#documentSuspended = true;
      this.#blink.clearAll();
      this.#search.suspend();
      this.#selection.suspend();
      return;
    }
    if (!this.#documentSuspended) return;
    this.#documentSuspended = false;
    this.#blink.cursorVisible = true;
    this.#blink.textBlinkVisible = true;
    if (this.#visible && this.#host) {
      try {
        if (!this.#buffers.uniformBuffer) this.#initializeGpuResources(this.runtime.resources());
        this.#resizeToHost();
      } catch (error) { this.options.onError(toError(error)); return; }
    }
    this.#buffers.forcePresent = true;
    this.#binding?.invalidate();
    if (this.#visible) this.#search.resume();
    this.#blink.armCursorBlink();
    this.#blink.syncTextBlink();
    this.runtime.schedule(this);
  }

  handleDeviceLoss(): void { this.handleVisibilityChange(false); this.#releaseGpuResources(); this.#coverCanvas(); }
  #coverCanvas(): void { if (this.#revealed) { this.#revealed = false; this.#updateRootBackground(); } }

  diagnostics(): WebGpuTerminalSurfaceStats {
    return buildWebGpuSurfaceStats(
      this.#frameCount, this.#binding, this.#gridResizeCount, this.#deferredGridResizeCount,
      this.#buffers, this.options.model, this.#metrics, this.#visible, this.#documentSuspended,
      this.#focused, this.#fitQueue,
    );
  }

  dispose(): void {
    if (this.#disposed) return;
    this.detach();
    this.#disposed = true;
    this.#unsubscribeDamage();
    this.#unsubscribeResizeInteraction();
    this.#search.dispose();
    this.#selection.dispose();
    this.#scrollbarSync.dispose();
    this.#unsubscribeInteraction();
    this.#root.removeEventListener("pointerdown", this.#handlePointerDown);
    this.#links.dispose();
    this.#scrollbar.removeEventListener("scroll", this.#handleScroll);
  }

  readonly #handlePointerDown = (): void => { if (this.options.onRequestFocus) this.options.onRequestFocus(); else this.focus(); };
  readonly #handleInteraction = (): void => { if (this.#host && this.#visible && !this.#documentSuspended) this.runtime.interact(this); };
  readonly #handleWindowResize = (): void => { this.#queueFit(); };
  readonly #handleScroll = (): void => {
    if (!this.#host || !this.#visible || this.#documentSuspended) return;
    const offset = this.#scrollbarSync.readScrollOffset();
    if (offset === null) return;
    this.#handleInteraction();
    this.options.model.scrollTo(offset);
  };

  #initializeGpuResources(resources: WebGpuSharedResources): void {
    if (!this.#host) return;
    try {
      this.#metrics = metricsForScale(this.#metrics, devicePixelScale());
      this.#contrast = currentTextContrast();
      const atlasLease = this.runtime.acquireGlyphAtlas(this.#metrics, this);
      this.#buffers.initialize(resources, atlasLease, this.options.model.cols * this.options.model.rows);
    } catch (error) { this.#releaseGpuResources(); throw error; }
  }
  #activateGpuResources(): void {
    if (!this.#host) return;
    if (!this.#runtimeRegistered) { this.#binding = this.runtime.register(this, this.#host); this.#runtimeRegistered = true; }
    if (this.#documentSuspended || this.#buffers.uniformBuffer) return;
    try { this.#initializeGpuResources(this.runtime.resources()); }
    catch (error) { this.#leaveWindow(); this.#releaseGpuResources(); throw error; }
  }
  #deactivateGpuResources(): void { this.#leaveWindow(); this.#releaseGpuResources(); }
  #leaveWindow(): void {
    if (this.#runtimeRegistered) { this.runtime.unregister(this); this.#runtimeRegistered = false; }
    this.#binding = null; this.#revealed = false; this.#buffers.hasFrame = false; this.#updateRootBackground();
  }
  #releaseGpuResources(): void { this.#buffers.release(); this.#blink.blinkingCells = 0; }

  recoverFit(bounds: TerminalFitBounds, scale: number, missedResize: boolean): boolean {
    if (!missedResize && this.#metrics.scale === scale) return false;
    if (missedResize || !this.#fitQueue.pending) this.#fitQueue.request(bounds);
    return true;
  }
  #queueFit(bounds?: TerminalFitBounds): void {
    if (!this.#host) return;
    const measured = bounds ?? measureHostBounds(this.#host, this.#root);
    this.#reportBounds(measured);
    this.#fitQueue.request(measured);
    this.runtime.schedule(this);
  }
  #reportBounds(bounds: TerminalFitBounds): void {
    if (bounds.left === undefined || bounds.top === undefined) return;
    this.#binding?.setBounds({ left: bounds.left, top: bounds.top, width: bounds.width, height: bounds.height });
  }
  #applyQueuedFit(): void {
    if (!this.#host) return;
    const bounds = this.#fitQueue.take(() => measureHostBounds(this.#host, this.#root));
    if (bounds) this.#resizeToHost(bounds, false, true);
    if (this.#compactAfterResize && !this.#resizeInteractionActive && !this.options.model.presentationSuppressed()) {
      this.#compactAfterResize = false;
      this.options.model.compactPresentationResources();
      this.#compactCells = true;
      this.#buffers.forceFullRedraw = true;
    }
  }
  #resizeToHost(measuredBounds?: TerminalFitBounds, scheduleRender = true, observed = false): void {
    if (!this.#host || !this.#binding || !this.#visible || this.#documentSuspended || !this.#buffers.uniformBuffer) return;
    this.#fitQueue.clear();
    const bounds = measuredBounds ?? measureHostBounds(this.#host, this.#root);
    this.#reportBounds(bounds);
    this.#scrollbarSync.invalidate();
    this.#scrollbarViewportHeight = Math.round(bounds.height);
    fitWebGpuHost({
      bounds, metrics: this.#metrics, model: this.options.model, resizeSync: this.#resizeSync,
      selection: this.#selection, buffers: this.#buffers,
      resizeInteractionActive: this.#resizeInteractionActive, observed, scheduleRender,
      benchId: this.benchId,
      onScaleChanged: (scale) => {
        this.#metrics = metricsForScale(this.#metrics, scale);
        this.handleRuntimeReset(this.runtime.resources());
        return this.#metrics;
      },
      onError: (error) => this.options.onError(error),
      onDeferred: (b) => { this.#heldBounds = b; this.#deferredGridResizeCount += 1; },
      onApplied: () => { this.#heldBounds = null; this.#gridResizeCount += 1; },
      updateScrollbar: () => this.#updateScrollbar(),
      schedule: () => this.runtime.schedule(this),
    });
  }
  #updateScrollbar(): void {
    if (!this.#host || !this.#visible || this.#documentSuspended) return;
    this.#scrollbarSync.sync(this.#scrollbarViewportHeight, this.#scrollbar, this.#scrollbarContent, this.options.model, this.#metrics.cellHeight);
  }
  #updateRootBackground(): void { this.#root.style.backgroundColor = this.#revealed ? "transparent" : rgbToCss(this.#theme.background); }
  #assertLive(): void { if (this.#disposed) throw new Error("WebGPU terminal surface is disposed"); }
}
