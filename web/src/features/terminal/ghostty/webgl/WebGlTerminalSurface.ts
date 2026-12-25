import { terminalWindowFocused } from "@/core/renderScheduling";
import { bindTerminalInteraction } from "@/features/terminal/ghostty/input/terminalInteraction";
import { TerminalScrollbarSync } from "@/features/terminal/ghostty/gpu/terminalScrollbar";
import { subscribeWindowPresentation, terminalWindowPresentation } from "@/core/windowPresentation";
import type { WindowPresentation } from "@/core/WindowPresentationPolicy";
import type { TerminalSurface } from "@/features/terminal/backend/contracts";
import { isPrimaryModifierPressed } from "@/core/platform";
import { noteTerminalHostResize } from "@/core/terminalResizeGesture";
import { subscribeTerminalResizeInteraction, terminalResizeInteractionActive } from "@/core/terminalResizeInteraction";
import { TerminalResizeSync } from "@/features/terminal/lib/terminalResizeSync";
import { type DeferredTerminalLinks, deferTerminalLinks } from "../core/terminalLinksLoader";
import { DevicePixelRatioMonitor } from "../gpu/DevicePixelRatioMonitor";
import { type CssSize, windowInnerSize } from "../gpu/GestureBacking";
import { TerminalFitQueue } from "../gpu/TerminalFitQueue";
import type { TerminalFontMetrics, TerminalGpuTheme } from "../gpu/terminalVisuals";
import { devicePixelScale, metricsEqual, metricsForScale, rgbToCss } from "../gpu/terminalVisuals";
import { currentTextContrast } from "../gpu/textContrast";
import { GhosttySearchController } from "../search/GhosttySearchController";
import { TerminalSelectionController } from "../selection/TerminalSelectionController";
import { WebGlPoolExhaustedError } from "./WebGlPoolExhaustedError";
import { getWebGlTerminalRuntime, type WebGlRuntimeSurface, type WebGlTerminalRuntime } from "./WebGlTerminalRuntime";
import type { WebGlCellRenderer } from "./WebGlCellRenderer";
import {
  type WebGlTerminalSurfaceOptions,
  type WebGlTerminalSurfaceStats,
  createWebGlSurfaceElements,
  fitWebGlHost,
  toError,
} from "./webGlSurfaceDom";
import { WebGlSurfaceBlink } from "./webGlSurfaceBlink";

export type { WebGlTerminalSurfaceOptions, WebGlTerminalSurfaceStats };

export class WebGlTerminalSurface implements TerminalSurface, WebGlRuntimeSurface {
  readonly backend = "ghostty-webgl" as const;

  private readonly input: HTMLTextAreaElement;
  private readonly root: HTMLDivElement;
  private readonly scrollbar: HTMLDivElement;
  private readonly scrollbarContent: HTMLDivElement;
  private readonly resizeObserver: ResizeObserver;
  private readonly unsubscribeDamage: () => void;
  private readonly unsubscribeResizeInteraction: () => void;
  private readonly unsubscribeInteraction: () => void;
  private readonly selection: TerminalSelectionController;
  private readonly search: GhosttySearchController;
  private readonly runtime: WebGlTerminalRuntime;
  private readonly pixelRatioMonitor: DevicePixelRatioMonitor;
  private readonly fitQueue = new TerminalFitQueue();
  private readonly resizeSync: TerminalResizeSync;
  private readonly blink: WebGlSurfaceBlink;
  private renderer: WebGlCellRenderer | null = null;
  private metrics: TerminalFontMetrics;
  private theme: TerminalGpuTheme;
  private host: HTMLElement | null = null;
  private scale = 1;
  private visible = true;
  private readonly scrollbarSync = new TerminalScrollbarSync();
  private scrollbarViewportHeight = 0;
  private focused = false;
  private documentSuspended = !terminalWindowPresentation().visible;
  private resizeInteractionActive = terminalResizeInteractionActive();
  /** The window's inner size when the current gesture began; a change means the window is the one moving. */
  private gestureStartInner: CssSize = windowInnerSize();
  private compactAfterResize = false;
  private windowFocused = terminalWindowFocused();
  private frameCount = 0;
  private rendererRecoveryCount = 0;
  private consecutiveRendererErrors = 0;
  private recoveringRenderer = false;
  private contentRevision: number;
  private readonly links: DeferredTerminalLinks;
  private applyingFit = false;
  private readonly unsubscribePresentation: () => void;
  private disposed = false;

  constructor(private readonly options: WebGlTerminalSurfaceOptions) {
    this.runtime = getWebGlTerminalRuntime();
    this.metrics = options.metrics;
    this.theme = options.theme;
    this.blink = new WebGlSurfaceBlink(options.cursorBlink, {
      isWindowFocused: () => this.windowFocused,
      isDocumentSuspended: () => this.documentSuspended,
      isFocused: () => this.focused,
      isVisible: () => this.visible,
      isAttached: () => this.host !== null,
      schedule: () => this.runtime.schedule(this),
    });
    this.pixelRatioMonitor = new DevicePixelRatioMonitor(() => {
      try { this.resizeToHost(); } catch (error) { this.handleRendererError(toError(error)); }
    });
    this.resizeSync = new TerminalResizeSync({
      model: {
        get cols() { return options.model.cols; },
        get rows() { return options.model.rows; },
        resize: (cols, rows) => {
          this.applyingFit = true;
          try { options.model.resize(cols, rows); } finally { this.applyingFit = false; }
        },
      },
      notify: options.onResize,
    });
    options.model.setCursorOptions(options.cursorStyle, options.cursorBlink);
    this.contentRevision = options.model.revision();
    const elements = createWebGlSurfaceElements(this.theme);
    this.input = elements.input;
    this.root = elements.root;
    this.scrollbar = elements.scrollbar;
    this.scrollbarContent = elements.scrollbarContent;

    this.unsubscribeInteraction = bindTerminalInteraction(this.root, this.handleInteraction);
    this.selection = new TerminalSelectionController({
      model: options.model,
      target: this.root,
      cellSize: () => this.cellSize(),
      shouldIgnoreTarget: (target) => target instanceof Node && this.scrollbar.contains(target),
      onChange: () => { if (!this.applyingFit) this.runtime.schedule(this); },
    });
    this.root.style.cursor = "text";
    this.links = deferTerminalLinks({
      target: this.root,
      keyTarget: window,
      isModifier: isPrimaryModifierPressed,
      model: options.model,
      scrollbar: this.scrollbar,
      geometry: () => ({
        cellWidth: this.metrics.cellWidth,
        cellHeight: this.metrics.cellHeight,
        shiftY: 0,
        color: rgbToCss(this.theme.foreground),
      }),
      onActivate: (hit) => options.onOpenLink?.(hit),
    });
    this.search = new GhosttySearchController(options.model, () => {
      if (this.applyingFit) return;
      this.renderer?.resetModel();
      this.runtime.schedule(this);
    });

    this.resizeObserver = new ResizeObserver((entries) => {
      const bounds = entries[entries.length - 1]?.contentRect;
      if (bounds) noteTerminalHostResize(this);
      this.queueFit(bounds);
    });
    this.unsubscribeDamage = options.model.subscribeDamage(() => {
      if (!this.visible || this.documentSuspended || !this.host) return;
      this.blink.cursorVisible = true;
      this.blink.textBlinkVisible = true;
      this.links.invalidate();
      this.search.invalidate();
      if (!this.applyingFit) this.runtime.schedule(this);
      this.blink.armCursorBlink();
    });
    this.unsubscribeResizeInteraction = subscribeTerminalResizeInteraction((active) => {
      this.resizeInteractionActive = active;
      if (active) { this.gestureStartInner = windowInnerSize(); return; }
      // The gesture is over: the grid follows the final size once and the backing shrinks to fit it.
      this.compactAfterResize = true;
      this.fitQueue.request();
      this.runtime.schedule(this);
    });
    this.root.addEventListener("pointerdown", this.handlePointerDown);
    this.scrollbar.addEventListener("scroll", this.handleScroll);
    this.unsubscribePresentation = subscribeWindowPresentation(this.handleVisibilityChange);
  }

  attach(container: HTMLElement): void {
    this.assertLive();
    if (this.host === container) return;
    if (this.host) this.detach();
    this.host = container;
    container.appendChild(this.root);
    this.syncScale();
    this.scrollbarSync.forget();
    this.pixelRatioMonitor.start();
    this.resizeObserver.observe(container);
    if (this.visible && !this.documentSuspended) {
      try { this.acquireRenderer(); this.resizeToHost(); } catch (error) { this.handleRendererError(toError(error)); return; }
    }
    this.updateScrollbar();
    if (this.visible && !this.documentSuspended) this.runtime.schedule(this);
  }

  detach(): void {
    if (!this.host) return;
    this.resizeObserver.disconnect();
    this.fitQueue.clear();
    this.pixelRatioMonitor.stop();
    this.blink.clearAll();
    this.runtime.release(this);
    this.renderer = null;
    this.root.remove();
    this.host = null;
  }

  focus(): void { if (this.host && this.visible) this.input.focus({ preventScroll: true }); }

  handleWindowFocus(focused: boolean): void {
    this.windowFocused = focused;
    const wasVisible = this.blink.cursorVisible;
    const textWasVisible = this.blink.textBlinkVisible;
    this.blink.cursorVisible = true;
    this.blink.armCursorBlink();
    this.blink.syncTextBlink();
    if ((!wasVisible && this.blink.nativeCursorVisible) || !textWasVisible) this.runtime.schedule(this);
  }

  setFocused(focused: boolean): void {
    if (this.focused === focused) return;
    this.focused = focused;
    this.blink.cursorVisible = true;
    if (focused) this.blink.armCursorBlink();
    else this.blink.clearCursorTimer();
    this.runtime.schedule(this);
  }

  setVisible(visible: boolean): void {
    if (this.visible === visible) return;
    this.visible = visible;
    this.scrollbarSync.invalidate();
    this.root.style.visibility = visible ? "visible" : "hidden";
    if (visible) {
      if (!this.documentSuspended) this.search.resume();
      if (this.host && !this.renderer && !this.documentSuspended) {
        this.syncScale();
        try { this.acquireRenderer(); this.resizeToHost(); } catch (error) { this.handleRendererError(toError(error)); return; }
      }
      this.renderer?.resetModel();
      this.runtime.schedule(this);
      this.blink.armCursorBlink();
    } else {
      this.blink.clearAll();
      this.blink.textBlinkVisible = true;
      this.search.suspend();
      this.selection.suspend();
      this.runtime.release(this);
      this.renderer = null;
      this.options.model.releasePresentationResources();
    }
  }

  setCursorOptions(blink: boolean, style: "block" | "underline" | "bar"): void {
    this.options.model.setCursorOptions(style, blink);
    this.blink.cursorBlinking = blink;
    this.blink.cursorVisible = true;
    this.blink.armCursorBlink();
    this.runtime.schedule(this);
  }

  setTheme(theme: TerminalGpuTheme): void {
    this.theme = theme;
    this.updateRootBackground();
    if (!this.renderer || !this.host || this.documentSuspended) return;
    try { this.acquireRenderer().resetModel(); this.runtime.schedule(this); } catch (error) { this.handleRendererError(toError(error)); }
  }

  setFontMetrics(metrics: TerminalFontMetrics): void {
    const next = metricsForScale(metrics, this.scale);
    if (metricsEqual(this.metrics, next)) return;
    this.metrics = next;
    if (this.renderer && this.host && !this.documentSuspended) {
      try { this.acquireRenderer(); this.resizeToHost(); this.renderer?.resetModel(); this.runtime.schedule(this); }
      catch (error) { this.handleRendererError(toError(error)); }
    }
    this.updateScrollbar();
  }

  cellSize(): { readonly width: number; readonly height: number } {
    return { width: this.metrics.cellWidth, height: this.metrics.cellHeight };
  }

  /** The fallback draws its grid top-anchored during a gesture: nothing is shifted. */
  gridShiftY(): number { return 0; }

  setCursorEnabled(enabled: boolean): void {
    if (this.blink.cursorEnabled === enabled) return;
    this.blink.cursorEnabled = enabled;
    this.blink.cursorVisible = true;
    this.blink.armCursorBlink();
    this.runtime.schedule(this);
  }

  getSelection(): string | null { this.selection.reconcile(); return this.selection.text(); }
  getSelectionAsync(): Promise<string> | null { this.selection.reconcile(); return this.selection.textAsync(); }
  searchController(): GhosttySearchController { return this.search; }
  inputElement(): HTMLTextAreaElement { return this.input; }
  eventTarget(): HTMLElement { return this.root; }
  requestFrame(): void { this.runtime.schedule(this); }
  isFocused(): boolean { return this.focused; }

  renderFrame(renderer: WebGlCellRenderer): boolean {
    if (this.disposed || !this.visible || this.documentSuspended || !this.host) return false;
    this.applyQueuedFit();
    if (renderer !== this.renderer) { this.runtime.schedule(this); return false; }
    if (this.options.model.deferPresentation()) return false;
    const revision = this.options.model.revision();
    if (revision !== this.contentRevision) { this.contentRevision = revision; this.links.invalidate(); }
    this.selection.reconcile();
    this.search.refreshOverlay();
    this.updateScrollbar();
    const cursor = this.options.model.cursor();
    this.blink.nativeCursorVisible =
      cursor.visible && cursor.x >= 0 && cursor.x < this.options.model.cols && cursor.y >= 0 && cursor.y < this.options.model.rows;
    this.blink.cursorBlinking = cursor.blinking;
    this.blink.armCursorBlink();
    const rendered = renderer.render({
      model: this.options.model,
      damage: this.options.model.consumeDamage(),
      cursorVisible: this.blink.cursorEnabled && this.blink.cursorVisible,
      textBlinkVisible: this.blink.textBlinkVisible,
      selection: this.selection.normalizedBounds(),
      searchMatchAt: (row, column) => this.search.matchAt(row, column),
    });
    this.blink.hasBlinkingCells = renderer.hasBlinkingCells;
    this.blink.syncTextBlink();
    if (!rendered) { this.options.onFrame?.(); return false; }
    this.consecutiveRendererErrors = 0;
    this.frameCount += 1;
    if (this.frameCount === 1) this.options.onFirstFrame?.();
    this.options.onFrame?.();
    return true;
  }

  handleRendererError(error: Error): void {
    if (this.disposed) return;
    this.discardRenderer();
    this.blink.clearAll();
    if (this.documentSuspended) return;
    if (error instanceof WebGlPoolExhaustedError || this.recoveringRenderer || this.consecutiveRendererErrors > 0 || !this.visible || !this.host) {
      this.options.onError(error);
      return;
    }
    this.consecutiveRendererErrors += 1;
    this.recoveringRenderer = true;
    try {
      this.acquireRenderer();
      this.resizeToHost();
      this.renderer?.resetModel();
      this.rendererRecoveryCount += 1;
      this.runtime.schedule(this);
    } catch (recoveryError) {
      this.discardRenderer();
      this.options.onError(new Error(`WebGL renderer recovery failed after ${error.message}: ${toError(recoveryError).message}`));
    } finally {
      this.recoveringRenderer = false;
    }
  }

  diagnostics(): WebGlTerminalSurfaceStats {
    return {
      frames: this.frameCount, cols: this.options.model.cols, rows: this.options.model.rows,
      visible: this.visible, documentSuspended: this.documentSuspended, focused: this.focused,
      renderer: this.renderer?.diagnostics() ?? null, rendererRecoveries: this.rendererRecoveryCount,
      fit: this.fitQueue.diagnostics(),
    };
  }

  dispose(): void {
    if (this.disposed) return;
    this.detach();
    this.disposed = true;
    this.unsubscribeDamage();
    this.unsubscribeResizeInteraction();
    this.search.dispose();
    this.selection.dispose();
    this.scrollbarSync.dispose();
    this.unsubscribeInteraction();
    this.root.removeEventListener("pointerdown", this.handlePointerDown);
    this.links.dispose();
    this.scrollbar.removeEventListener("scroll", this.handleScroll);
    this.unsubscribePresentation();
  }

  private readonly handlePointerDown = (): void => {
    if (this.options.onRequestFocus) this.options.onRequestFocus();
    else this.focus();
  };

  private readonly handleVisibilityChange = ({ visible, reclaim }: WindowPresentation): void => {
    const wasSuspended = this.documentSuspended;
    this.documentSuspended = !visible;
    if (!visible) {
      this.blink.clearAll();
      this.blink.textBlinkVisible = true;
      this.search.suspend();
      this.selection.suspend();
      if (reclaim) {
        this.options.model.releasePresentationResources();
        this.discardRenderer();
        this.runtime.trimForHiddenDocument();
      }
      return;
    }
    if (!wasSuspended || !this.visible || !this.host) return;
    this.search.resume();
    try {
      this.syncScale();
      this.acquireRenderer();
      this.resizeToHost();
      this.renderer?.requestPresentation();
      this.runtime.schedule(this);
      this.blink.armCursorBlink();
    } catch (error) {
      this.handleRendererError(toError(error));
    }
  };

  private readonly handleInteraction = (): void => {
    if (!this.host || !this.visible || this.documentSuspended) return;
    this.runtime.interact(this);
  };

  private readonly handleScroll = (): void => {
    if (!this.host || !this.visible || this.documentSuspended) return;
    const offset = this.scrollbarSync.readScrollOffset();
    if (offset === null) return;
    this.handleInteraction();
    this.options.model.scrollTo(offset);
  };

  private discardRenderer(): void { this.runtime.discard(this); this.renderer = null; }
  private acquireRenderer(): WebGlCellRenderer {
    // Reconfiguration may dispose the previous lease before throwing.
    this.renderer = null;
    const renderer = this.runtime.acquire(this, this.root, this.profile());
    this.renderer = renderer;
    return renderer;
  }
  private profile() {
    return { metrics: this.metrics, theme: this.theme, scale: this.scale, contrast: currentTextContrast() } as const;
  }
  private queueFit(bounds?: Pick<DOMRectReadOnly, "width" | "height">): void {
    if (!this.host) return;
    this.fitQueue.request(bounds);
    this.runtime.schedule(this);
  }
  private applyQueuedFit(): void {
    if (!this.host) return;
    const bounds = this.fitQueue.take(() => this.host?.getBoundingClientRect() ?? { width: 0, height: 0 });
    if (bounds) this.resizeToHost(bounds, false, true);
    if (this.compactAfterResize && !this.resizeInteractionActive) {
      this.compactAfterResize = false;
      this.options.model.compactPresentationResources();
      this.renderer?.resetModel();
    }
  }

  /**
   * Fits the grid to the host. `observed` fits come from the host changing size: while a resize
   * gesture is live they keep the grid, the PTY and the renderer as they are (the host clips
   * or pads the canvas) and the final size is applied once when the gesture ends (see
   * `TerminalResizeSync`). Every other caller applies at once.
   */
  private resizeToHost(
    measuredBounds?: Pick<DOMRectReadOnly, "width" | "height">,
    scheduleRender = true,
    observed = false,
  ): void {
    if (!this.host || !this.renderer || this.documentSuspended) return;
    this.fitQueue.clear();
    if (devicePixelScale() !== this.scale) {
      this.syncScale();
      this.runtime.release(this);
      try { this.acquireRenderer(); } catch (error) { this.handleRendererError(toError(error)); return; }
    }
    this.scrollbarSync.invalidate();
    fitWebGlHost({
      host: this.host,
      renderer: this.renderer,
      metrics: this.metrics,
      model: this.options.model,
      resizeSync: this.resizeSync,
      selection: this.selection,
      resizeInteractionActive: this.resizeInteractionActive,
      gestureStartInner: this.gestureStartInner,
      scale: this.scale,
      observed,
      measuredBounds,
      onError: (error) => this.options.onError(error),
      onViewportHeight: (height) => { this.scrollbarViewportHeight = height; },
      updateScrollbar: () => this.updateScrollbar(),
      schedule: () => this.runtime.schedule(this),
      scheduleRender,
    });
  }

  /** Adopts the current ratio and re-measures the font at it. */
  private syncScale(): void { this.scale = devicePixelScale(); this.metrics = metricsForScale(this.metrics, this.scale); }
  private updateScrollbar(): void {
    if (!this.host || !this.visible || this.documentSuspended) return;
    this.scrollbarSync.sync(this.scrollbarViewportHeight, this.scrollbar, this.scrollbarContent, this.options.model, this.metrics.cellHeight);
  }
  private updateRootBackground(): void { this.root.style.backgroundColor = rgbToCss(this.theme.background); }
  private assertLive(): void { if (this.disposed) throw new Error("WebGL terminal surface is disposed"); }
}
